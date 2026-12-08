//! The Tasks tab's half of the pump. The overview reads `Attention`, which the Shell owns, beside
//! Browse and `Runs`, so the pump projects it once per change and posts an owned copy.

use std::fmt;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::message::{Phase, TaskCounts, ThreadId};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::tasks::{self, Group, Line, List, Overview, Sleeping};

use super::super::{Next, Owed, Shell};

/// How long typing rests before a search is read.
pub(crate) const SEARCH_DELAY: Duration = Duration::from_millis(150);

/// What the Tasks tab shows, as the pump last projected it. Its Debug prints no task's words.
#[derive(Clone, PartialEq)]
pub(crate) struct Cards {
    pub(crate) groups: Vec<(Group, Vec<Card>)>,
    /// The brain's counts: the tab's number and "Show sleeping"; none before they arrive.
    pub(crate) counts: Option<TaskCounts>,
    pub(crate) list: List,
    pub(crate) searching: bool,
    /// The search can't be sent, so no list comes.
    pub(crate) too_long: bool,
    pub(crate) sleeping: Sleeping,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            counts: None,
            list: List::Offline,
            searching: false,
            too_long: false,
            sleeping: Sleeping::Hidden,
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
            .field("searching", &self.searching)
            .field("too_long", &self.too_long)
            .field("sleeping", &self.sleeping)
            .finish()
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
    /// When a typed search is read, and the revision it waits on.
    pub(super) search_at: Option<(Instant, u64)>,
}

impl Shell {
    /// Reads a search whose typing rested, and posts the overview when what it shows changed.
    /// Only a link event other than streamed data, a list reply or a Tasks input projects again.
    pub(super) fn tasks_settle(&mut self, now: Instant) {
        let mut m = self.chat.0.borrow_mut();
        if let Some((_, revision)) = m.overview.search_at.filter(|(at, _)| now >= *at) {
            m.overview.search_at = None;
            m.browse.finish_search(revision);
            m.requests = true;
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
            too_long: m.browse.search_error.is_some(),
            sleeping: m.overview.sleeping,
            ..project(&overview)
        };
        if m.overview.told != cards {
            m.overview.told = cards.clone();
            self.owed.push(Owed::Next(Next::Tasks(cards)));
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
    };
    Cards {
        groups: overview
            .groups
            .iter()
            .map(|(group, cards)| (*group, cards.iter().map(card).collect()))
            .collect(),
        counts: overview.counts,
        list: overview.list,
        searching: overview.searching,
        ..Cards::default()
    }
}
