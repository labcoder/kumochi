//! The Tasks tab: its overview projection and the intent that sets input's target. No I/O.

use std::time::SystemTime;

use kumochi_protocol::message::{Phase, TaskCounts, TaskState, ThreadId, ThreadRow};

use crate::presence::kumo::task::{Attention, Status};
use crate::presence::wanted::Tab;
use crate::runs::{Runs, Target};
use crate::threads::Threads;

/// The overview's groups, in the order they show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    NeedsYou,
    Working,
    Done,
    Earlier,
    Sleeping,
}

/// A card's second line. Its Debug never prints what was said.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Line<'a> {
    /// A working task's live phase.
    Phase(Phase),
    /// The first line of the task's last message.
    Said(&'a str),
}

impl std::fmt::Debug for Line<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Phase(phase) => f.debug_tuple("Phase").field(phase).finish(),
            Self::Said(said) => write!(f, "Said({} bytes)", said.len()),
        }
    }
}

/// A card's delete, while it isn't settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    None,
    Deleting,
    DeleteFailed,
}

#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    pub row: &'a ThreadRow,
    pub line: Option<Line<'a>>,
    pub pending: Pending,
}

/// Whether the Sleeping group shows outside a search; the choice lasts the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sleeping {
    #[default]
    Hidden,
    Shown,
}

/// The window's content width, in points, from which Chat, Settings and Tasks lay out wide.
pub const WIDE_FROM: f32 = 720.0;

/// Whether a host `width` points wide lays out wide: Tasks' columns and sidebar, Chat's window
/// margins and Settings' wide sidebar. The panel is 520, so never.
pub fn wide(width: f32) -> bool {
    width >= WIDE_FROM
}

/// A column of the wide overview, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    NeedsYou,
    Working,
    Done,
    Sleeping,
}

impl Column {
    /// The groups it stacks, top to bottom: Done carries Earlier.
    pub fn groups(self) -> &'static [Group] {
        match self {
            Self::NeedsYou => &[Group::NeedsYou],
            Self::Working => &[Group::Working],
            Self::Done => &[Group::Done, Group::Earlier],
            Self::Sleeping => &[Group::Sleeping],
        }
    }

    /// The cards it shows: those of every group it stacks, out of `held`'s groups with their card
    /// counts, so a tile reads what its column holds and the tiles add up to the visible tasks.
    pub fn count(self, held: impl IntoIterator<Item = (Group, usize)>) -> usize {
        held.into_iter()
            .filter(|(group, _)| self.groups().contains(group))
            .map(|(_, cards)| cards)
            .sum()
    }
}

/// The wide overview's columns: the three always, so a card never moves sideways as another
/// column empties, and Sleeping last while the overview carries its group.
pub fn columns(groups: impl IntoIterator<Item = Group>) -> &'static [Column] {
    const ALL: [Column; 4] = [
        Column::NeedsYou,
        Column::Working,
        Column::Done,
        Column::Sleeping,
    ];
    if groups.into_iter().any(|group| group == Group::Sleeping) {
        &ALL
    } else {
        &ALL[..3]
    }
}

/// What the list can show before, or instead of, its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Offline,
    Loading,
    Failed,
    Ready,
}

#[derive(Debug)]
pub struct Overview<'a> {
    /// Only groups with cards; Sleeping only while shown or searching.
    pub groups: Vec<(Group, Vec<Card<'a>>)>,
    /// The brain's counts: the tab's number and "Show sleeping"; none before they arrive.
    pub counts: Option<TaskCounts>,
    pub list: List,
    /// The sleeping tasks this page holds and Sleeping hides.
    pub hidden: u32,
}

/// The overview of the current pair's listed tasks, newest activity first within each group.
/// `failed` is the task whose delete was answered with nothing changed.
pub fn overview<'a>(
    browse: &'a Threads,
    attention: &Attention,
    runs: &Runs,
    failed: Option<ThreadId>,
    (generation, wall): (u64, SystemTime),
    sleeping: Sleeping,
) -> Overview<'a> {
    let searching = browse.searching();
    let mut hidden = 0_u32;
    let mut cards: Vec<(Group, Card<'a>)> = browse
        .rows
        .iter()
        .filter_map(|row| {
            let (group, line) = match attention.state(generation, row, wall)? {
                Status::Working(_) => (Group::Working, attention.working_phase().map(Line::Phase)),
                Status::Saved(state) => (group(state), said(row)),
            };
            let pending = if runs.deleting().contains(&row.id) {
                Pending::Deleting
            } else if failed == Some(row.id) {
                Pending::DeleteFailed
            } else {
                Pending::None
            };
            Some((group, Card { row, line, pending }))
        })
        .filter(|(group, _)| {
            let shown = *group != Group::Sleeping || sleeping == Sleeping::Shown || searching;
            hidden += u32::from(!shown);
            shown
        })
        .collect();
    cards.sort_by_key(|(group, card)| {
        let activity = card
            .row
            .task
            .map_or(card.row.updated_ms, |fact| fact.last_activity_ms);
        (*group, std::cmp::Reverse((activity, card.row.id)))
    });
    let mut groups: Vec<(Group, Vec<Card<'a>>)> = Vec::new();
    for (group, card) in cards {
        match groups.last_mut() {
            Some((last, members)) if *last == group => members.push(card),
            _ => groups.push((group, vec![card])),
        }
    }
    let list = if !browse.online() {
        List::Offline
    } else if browse.listed {
        List::Ready
    } else if browse.failed {
        List::Failed
    } else {
        List::Loading
    };
    Overview {
        groups,
        counts: attention.counts(),
        list,
        hidden,
    }
}

fn group(state: TaskState) -> Group {
    match state {
        TaskState::NeedsYou => Group::NeedsYou,
        TaskState::Done => Group::Done,
        TaskState::Earlier => Group::Earlier,
        TaskState::Sleeping => Group::Sleeping,
    }
}

fn said(row: &ThreadRow) -> Option<Line<'_>> {
    (!row.last_line.is_empty()).then_some(Line::Said(&row.last_line))
}

/// How long ago a card's task last moved, in the unit its time shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ago {
    Now,
    Minutes(u32),
    Hours(u32),
    Days(u32),
    Weeks(u32),
}

/// The card's time from two Unix-millisecond clocks; a time ahead of `now_ms` is now.
pub fn ago(then_ms: i64, now_ms: i64) -> Ago {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    let minutes = now_ms.saturating_sub(then_ms) / 60_000;
    let count = |unit: i64| u32::try_from(minutes / unit).unwrap_or(u32::MAX);
    match minutes {
        ..1 => Ago::Now,
        1..HOUR => Ago::Minutes(count(1)),
        HOUR..DAY => Ago::Hours(count(HOUR)),
        DAY..WEEK => Ago::Days(count(DAY)),
        _ => Ago::Weeks(count(WEEK)),
    }
}

/// What the Tasks tab shows: the overview, a new task's empty conversation, or one task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Open {
    #[default]
    Overview,
    New,
    Task(ThreadId),
}

/// Makes input's target follow a changed tab or intent, and returns the intent that holds.
/// The Tasks tab addresses its open task or a new one; every other tab, and a hidden panel
/// (pass `Tab::Chat`), addresses Kumo. A refused open, such as a task that holds a delete slot,
/// keeps the target it had. A new task whose first message is still unanswered when the tab is
/// left returns as the overview, where its card shows. Call [`reconcile`] first after any link
/// event or confirmed delete, so a stale intent never undoes the target it moved.
#[must_use]
pub fn apply(tab: Tab, open: Open, runs: &mut Runs, browse: &mut Threads) -> Open {
    let left_new = tab != Tab::Tasks && runs.target() == Target::New && runs.new_task_owed();
    let wanted = match (tab, open) {
        (Tab::Tasks, Open::Task(thread)) => Target::Task(thread),
        (Tab::Tasks, Open::New) => Target::New,
        _ => Target::Kumo,
    };
    if runs.target() != wanted {
        match wanted {
            Target::Kumo => runs.back_to_kumo(),
            Target::New => {
                runs.select_thread(None);
            }
            Target::Task(thread) => {
                runs.select_thread(Some(thread));
            }
        }
    }
    if tab == Tab::Tasks {
        reconcile(runs, browse)
    } else if left_new {
        Open::Overview
    } else {
        open
    }
}

/// After a link event or a confirmed delete, which can move input's target, the Tasks tab's
/// intent that follows it: a new task that was named, a reply refused back to New, or a delete
/// that returned to Kumo. Call only while the Tasks tab is shown.
#[must_use]
pub fn reconcile(runs: &Runs, browse: &mut Threads) -> Open {
    let held = match runs.target() {
        Target::Kumo => Open::Overview,
        Target::New => Open::New,
        Target::Task(thread) => Open::Task(thread),
    };
    let thread = match held {
        Open::Task(thread) => Some(thread),
        Open::Overview | Open::New => None,
    };
    if browse.open != thread {
        browse.select(thread);
    }
    held
}

#[cfg(test)]
mod tests;
