//! The bounded history window's chat rows. Text stays with the event or live run that owns it.

use std::collections::HashSet;
use std::sync::Arc;

use kumochi_protocol::message::{
    DeliveryProof, DraftId, ErrorKey, EventId, HeldScreen, HistoryFailureCause, MAX_VISIBLE_SCENES,
    PageEvent, PageEventKind, RepeatHow, RunId, SceneId, ThreadId, Tool,
};

use super::{HistoryAnchor, HistoryEdge, Read, Threads, WindowReading};
use crate::runs::turn::{Tally, WorkGroup, is_work};
use crate::runs::{Asking, Shown};
use crate::strings::Text;

mod card;
mod fell_back;
mod handoff;
mod wants;

pub use card::{Card, CardFacts, Connected, card};
pub use fell_back::fell_back_line;
pub use wants::{Edges, Wants};

/// A local calendar day, counted from the Unix epoch in the reader's time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Day(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Event(EventId),
    /// The live answer's text before its first work, or all of it.
    Answer(RunId),
    /// The live answer's text after its work row `n`.
    AnswerAfter(RunId, u32),
    /// The live answer's work row `n`. A stored work row is keyed by its newest event.
    Work(RunId, u32),
    Day(Day),
    Greeting,
    Loading(HistoryEdge),
    Notice(Notice, Option<EventId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping(u64);

impl Mapping {
    pub fn generation(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Mine(Mine),
    Kumo(Answer),
    Work(WorkRow),
    Day,
    Notice,
    /// A saved issue's card, read from the history's issue cache.
    Issue(DraftId),
    Greeting,
    Loading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mine {
    pub delivery: Delivery,
    pub cause: Option<HistoryFailureCause>,
    /// What a hold carried into the turn, as the page reads it: its picture read as `Attached`
    /// or `Screen` is the receipt that a request carrying the screenshot may have left the
    /// machine, which a page shows only once sent; `Unsent` says no request carried it.
    pub screen: Option<HeldScreen>,
    /// What the page offers: only the thread's newest message, read at the newest end, failed
    /// in a way its delivery allows repeating.
    pub repeat: Option<RepeatHow>,
    pub asking: Asking,
    /// Why Claude Code refused it, when history saved no cause that says so.
    pub reason: Option<Reason>,
    /// Its words were for a model on this computer, and never reached the cloud model they were
    /// sent on to.
    pub for_local: bool,
    /// A later message repeated this one.
    pub asked_below: bool,
    /// The person typed or spoke it, as the page says.
    pub written: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// No proof was recorded when the value is `None`.
    Failed(Option<DeliveryProof>),
}

/// Why Claude Code refused a message, as its live run said. History never saves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reason {
    pub key: ErrorKey,
    /// Settings › Connections is where it's mended.
    pub connections: bool,
}

/// Facts supplied by the run owner, independent of what the event says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MineFacts {
    pub asking: Asking,
    pub reason: Option<Reason>,
}

/// The activity row: counted facts, never text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkRow {
    pub run: RunId,
    pub tally: Tally,
    /// The tool of a call running now, while the answer is being written.
    pub now: Option<Tool>,
    /// A live turn that failed or stopped on this work opens it by itself.
    pub opens: bool,
    /// A stored row's first and last event, read again for its entries.
    pub events: Option<(EventId, EventId)>,
    /// The stored drawings its work made, oldest first, each shown again on its own. Drawings on
    /// screen now, and a live row's, aren't offered.
    pub drawings: [Option<RowDrawing>; MAX_VISIBLE_SCENES],
}

/// A stored drawing a work row offers to show again, and how far that has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowDrawing {
    pub scene: SceneId,
    /// None until it is the drawing asked for; then how far it got, and its ask's id.
    pub preview: Option<(super::Preview, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Writing,
    Done,
    Stopped,
    BrokeOff,
    /// A saved segment makes no claim about the run's outcome.
    Stored,
}

/// Metadata for the current run preview, from its first word until stored history takes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveAnswer {
    pub thread: ThreadId,
    pub run: RunId,
    pub created_ms: i64,
    pub answer: Answer,
}

/// Current presentation facts from the run owner, not a second copy of the run state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunPreview<'a> {
    pub answer: Option<LiveAnswer>,
    pub clearing: Option<ThreadId>,
    /// What has arrived of the newest run, when it is the live answer's.
    pub shown: Option<&'a Shown>,
}

/// Lets the list rekey the preview in place: each live row's key, paired with the stored row
/// that took its place, while the two runs of rows line up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerHandoff {
    pub run: RunId,
    pub keys: Arc<[(RowKey, RowKey)]>,
}

impl AnswerHandoff {
    /// The stored key for a live one; any other key is its own.
    #[must_use]
    pub fn stored(&self, key: RowKey) -> RowKey {
        self.keys
            .iter()
            .find_map(|&(live, stored)| (live == key).then_some(stored))
            .unwrap_or(key)
    }

    /// The live key a stored row keeps in the list; any other key is its own.
    #[must_use]
    pub fn live(&self, key: RowKey) -> RowKey {
        self.keys
            .iter()
            .find_map(|&(live, stored)| (stored == key).then_some(live))
            .unwrap_or(key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Notice {
    ReadFailed(HistoryEdge),
    Unavailable,
    Issue,
    TaskDeleted,
    ModelChanged,
    /// Kumo's note that the user's turn in its chat stopped a working task.
    TaskStopped,
    /// The next turn leaves out the ones before it, which were for a model on this computer.
    TurnsLeftOut,
    /// Older turns no longer fit the request and no summary covers them.
    OlderLeftOut,
    /// The model on this computer took the turn before it, and why.
    FellBack,
    Screen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    Unknown,
    Newest,
    Evicted,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    Following,
    /// The reader left the end, but this layout has not identified a stored message.
    Paused,
    At(HistoryAnchor),
}

impl Tail {
    pub fn follows(self, reading: Reading) -> bool {
        self == Self::Newest && reading == Reading::Following
    }
}

/// The current row mapping for one member of a `Threads::bounded_pair()`.
#[derive(Debug, Default)]
pub struct ChatRows {
    rows: Vec<(RowKey, Row)>,
    mapping: u64,
    revision: Option<u64>,
}

impl ChatRows {
    pub fn rows(&self) -> &[(RowKey, Row)] {
        &self.rows
    }

    /// Whether `event` is a failed message whose words were for a model on this computer and never
    /// reached the cloud model they were sent on to.
    pub fn for_local(&self, event: EventId) -> bool {
        self.rows.iter().any(
            |(key, row)| matches!((key, row), (RowKey::Event(id), Row::Mine(mine)) if *id == event && mine.for_local),
        )
    }

    /// How these rows offer repeating `event`.
    pub fn offered(&self, event: EventId) -> Option<RepeatHow> {
        self.rows.iter().find_map(|(key, row)| match (key, row) {
            (RowKey::Event(id), Row::Mine(mine)) if *id == event => mine.repeat,
            _ => None,
        })
    }

    pub fn mapping(&self) -> Mapping {
        Mapping(self.mapping)
    }

    /// Refresh after a history or preview metadata change, before using list indices.
    /// Text growth alone doesn't require an update. Pass only the current run preview,
    /// after its owner has applied any Clear or connection change.
    /// The day conversion belongs to the caller so it can account for local time and DST.
    pub fn update(
        &mut self,
        threads: &Threads,
        preview: RunPreview<'_>,
        day_at: impl Fn(i64) -> Day,
        facts: impl Fn(&PageEvent) -> MineFacts,
    ) -> Option<AnswerHandoff> {
        let same_history = self.revision == Some(threads.history_revision());
        let rows = project(threads, preview, day_at, facts);
        let handoff = threads
            .proven
            .filter(|_| same_history)
            .and_then(|run| handoff::handoff(threads, run, preview.shown, &self.rows, &rows));
        if !same_history
            || self
                .rows
                .iter()
                .map(|(key, _)| key)
                .ne(rows.iter().map(|(key, _)| key))
        {
            self.mapping = self.mapping.wrapping_add(1);
        }
        self.revision = Some(threads.history_revision());
        self.rows = rows;
        handoff
    }

    /// The rows above `key`'s that hold the same answer's text, oldest first: work splits an answer
    /// into several. None when its first rows may not be loaded.
    pub fn answer_above(&self, threads: &Threads, key: RowKey) -> Option<Vec<RowKey>> {
        let stored = |id: EventId| threads.events.iter().find(|event| event.id == id);
        let run = match key {
            RowKey::Answer(run) | RowKey::AnswerAfter(run, _) => run,
            RowKey::Event(id) => match stored(id)?.run {
                Some(run) => run,
                None => return Some(Vec::new()),
            },
            _ => return None,
        };
        let oldest = threads.events.last().and_then(|event| event.run);
        if threads.before.is_some() && oldest == Some(run) {
            return None;
        }
        let same = |key: RowKey| match key {
            RowKey::Answer(of) | RowKey::AnswerAfter(of, _) => of == run,
            RowKey::Event(id) => stored(id).is_some_and(|event| event.run == Some(run)),
            _ => false,
        };
        let end = self.rows.iter().position(|(at, _)| *at == key)?;
        Some(
            self.rows[..end]
                .iter()
                .filter(|(at, row)| matches!(row, Row::Kumo(_)) && same(*at))
                .map(|(at, _)| *at)
                .collect(),
        )
    }

    /// Resolve a current measurement to the nearest stored message. For a decoration or a
    /// live-only row, snap to that message's start rather than carrying another row's offset.
    pub fn measured_anchor(
        &self,
        threads: &Threads,
        mapping: Mapping,
        index: usize,
        offset: f32,
    ) -> Option<HistoryAnchor> {
        if mapping != self.mapping()
            || self.revision != Some(threads.history_revision())
            || index >= self.rows.len()
            || !offset.is_finite()
            || offset < 0.0
        {
            return None;
        }
        let (at, event) = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(at, (key, row))| match (key, row) {
                (RowKey::Event(event), Row::Mine(_) | Row::Kumo(_)) => Some((at, *event)),
                _ => None,
            })
            .min_by_key(|(at, _)| (at.abs_diff(index), *at < index))?;
        threads.history_anchor(HistoryAnchor {
            event,
            offset: if at == index { offset } else { 0.0 },
        })
    }
}

impl Threads {
    pub fn chat_tail(&self) -> Tail {
        if !self.loaded
            || self.chat_window().is_none()
            || (self.events.is_empty() && self.before.is_none() && !self.known_chat_thread())
        {
            Tail::Unknown
        } else if self.has_newer_events() {
            Tail::Evicted
        } else {
            Tail::Newest
        }
    }

    /// The reader's intent is separate from the edge the list can currently reach.
    pub fn chat_scrolled(&mut self, reading: Reading, edge: HistoryEdge) -> bool {
        if let Reading::At(anchor) = reading
            && self.history_anchor(anchor).is_none()
        {
            return false;
        }
        let Some(window) = &mut self.window else {
            return false;
        };
        window.reading = match reading {
            Reading::Following => WindowReading::Following,
            Reading::Paused => WindowReading::EdgeOnly,
            Reading::At(anchor) => WindowReading::Anchored(anchor.event),
        };
        self.page_at(edge)
    }

    /// Jump straight to the newest page, not one page forward through an evicted tail.
    pub fn latest_chat(&mut self) {
        if self.chat_window().is_none() {
            return;
        }
        if self.chat_tail() == Tail::Newest {
            if self
                .event_pending
                .is_some_and(|pending| pending.read == Read::More)
            {
                self.discard_event_page();
            }
            if self.event_needed == Some(Read::More) {
                self.event_needed = None;
            }
            if let Some(window) = &mut self.window {
                window.reading = WindowReading::Following;
                if window.failed == Some(Read::More) {
                    window.failed = None;
                }
            }
            return;
        }
        self.discard_event_page();
        if let Some(window) = &mut self.window {
            window.reading = WindowReading::Following;
            window.refresh = None;
            if let Some(note) = &mut window.note {
                note.request = None;
            }
        }
        self.event_needed = Some(Read::First);
    }

    /// Retry the failed history page, not a failed message or a task-list request.
    pub fn retry_chat_history(&mut self) {
        if !self.reading() {
            self.event_needed = self.chat_window().and_then(|window| window.failed);
        }
    }

    fn chat_window(&self) -> Option<&super::HistoryWindow> {
        let thread = self.open?;
        self.window
            .as_ref()
            .filter(|_| self.online() && !self.deleting.contains(&thread) && !self.exhausted())
    }

    fn known_chat_thread(&self) -> bool {
        self.open.is_some_and(|thread| {
            self.cleared_main == Some(thread)
                || self
                    .settings
                    .as_ref()
                    .is_some_and(|settings| settings.main_thread == thread)
                || self.fresh_row(thread).is_some()
        })
    }
}

fn current_read(threads: &Threads) -> Option<Read> {
    threads
        .event_pending
        .filter(|pending| pending.revision == threads.history_revision())
        .map(|pending| pending.read)
        .or(threads.event_needed)
}

fn read_status(threads: &Threads, failed: Option<Read>) -> Option<(RowKey, Row)> {
    let edge = |read| match read {
        Read::More => HistoryEdge::Older,
        Read::Newer => HistoryEdge::Newer,
        Read::First if threads.has_newer_events() => HistoryEdge::Newer,
        _ => HistoryEdge::Inside,
    };
    if let Some(read) = current_read(threads)
        && (!threads.loaded || edge(read) != HistoryEdge::Inside || failed == Some(read))
    {
        return Some((RowKey::Loading(edge(read)), Row::Loading));
    }
    if let Some(read) = failed {
        return Some((
            RowKey::Notice(Notice::ReadFailed(edge(read)), None),
            Row::Notice,
        ));
    }
    (!threads.loaded).then_some((RowKey::Loading(HistoryEdge::Inside), Row::Loading))
}

fn answers(event: &PageEvent, run: RunId) -> bool {
    event.kind == PageEventKind::AssistantText && event.run == Some(run)
}

/// The stored events the live preview stands for until it hands over.
fn previewed(event: &PageEvent, run: RunId) -> bool {
    event.run == Some(run) && (event.kind == PageEventKind::AssistantText || is_work(&event.kind))
}

/// A stored work row's entries, oldest first.
#[must_use]
pub fn stored_work(threads: &Threads, run: RunId, (first, last): (EventId, EventId)) -> WorkGroup {
    WorkGroup::from_events(
        threads
            .events
            .iter()
            .rev()
            .filter(|e| e.run == Some(run) && (first..=last).contains(&e.id) && is_work(&e.kind)),
    )
}

fn project(
    threads: &Threads,
    run: RunPreview<'_>,
    day_at: impl Fn(i64) -> Day,
    facts: impl Fn(&PageEvent) -> MineFacts,
) -> Vec<(RowKey, Row)> {
    let Some(window) = threads.chat_window() else {
        return vec![(RowKey::Notice(Notice::Unavailable, None), Row::Notice)];
    };
    let (newer, leading) = match read_status(threads, window.failed) {
        Some(
            row @ (
                RowKey::Loading(HistoryEdge::Newer)
                | RowKey::Notice(Notice::ReadFailed(HistoryEdge::Newer), None),
                _,
            ),
        ) => (Some(row), None),
        row => (None, row),
    };
    let mut rows: Vec<_> = leading.into_iter().collect();
    if !threads.loaded {
        rows.extend(newer);
        return rows;
    }

    let preview = run.answer.filter(|answer| {
        Some(answer.thread) == threads.open
            && threads.chat_tail() == Tail::Newest
            && (threads.proven != Some(answer.run)
                || !threads
                    .events
                    .iter()
                    .any(|event| previewed(event, answer.run)))
    });
    let note = threads.visible_screen_note();
    let newest = (threads.chat_tail() == Tail::Newest)
        .then(|| {
            threads
                .events
                .iter()
                .filter(|event| is_mine(&event.kind))
                .map(|event| event.id)
                .max()
        })
        .flatten();
    let mut days = HashSet::new();
    let (mut in_preview, mut later) = (false, Vec::new());
    for group in threads.history_groups() {
        let event = &group[0];
        if preview.is_some_and(|answer| previewed(event, answer.run)) {
            // The live preview stands for it until it hands over.
            in_preview = true;
        } else if in_preview && !is_mine(&event.kind) {
            // Its place is inside or after the live preview: it waits for the same handover, or
            // follows a preview that none is coming for.
            later.push(event);
        } else if is_work(&event.kind) {
            if !fold_work(&mut rows, group, threads) {
                let work = WorkRow {
                    run: event.run.unwrap_or_default(),
                    tally: Tally::default(),
                    now: None,
                    opens: false,
                    events: Some((event.id, event.id)),
                    drawings: [None; MAX_VISIBLE_SCENES],
                };
                let row = (RowKey::Event(event.id), Row::Work(work));
                push_dated(&mut rows, &mut days, day_at(event.created_ms), row);
                fold_work(&mut rows, group, threads);
            }
        } else if let Some(row) = project_event(event, newest, &facts) {
            push_dated(&mut rows, &mut days, day_at(event.created_ms), row);
        }
        if note.is_some_and(|note| note.after == Some(event.id)) {
            rows.push((RowKey::Notice(Notice::Screen, Some(event.id)), Row::Notice));
        }
    }
    if let Some(answer) = preview {
        let day = day_at(answer.created_ms);
        if days.insert(day) {
            rows.push((RowKey::Day(day), Row::Day));
        }
        live_rows(
            &mut rows,
            answer,
            run.shown.filter(|shown| shown.run == answer.run),
        );
        if hands_over(threads, answer) {
            later.clear();
        }
        for event in later {
            if let Some(row) = project_event(event, newest, &facts) {
                push_dated(&mut rows, &mut days, day_at(event.created_ms), row);
            }
        }
    }
    rows.extend(newer);
    if rows.is_empty() && threads.before.is_none() && !threads.has_newer_events() {
        rows.push(empty_row(threads, run.clearing));
    }
    rows
}

/// The one row of a conversation with nothing in it.
fn empty_row(threads: &Threads, clearing: Option<ThreadId>) -> (RowKey, Row) {
    if !threads.known_chat_thread() {
        (RowKey::Notice(Notice::Unavailable, None), Row::Notice)
    } else if clearing == threads.open
        || matches!(
            (current_read(threads), threads.event_needed),
            (Some(Read::Repair | Read::Refresh), _) | (_, Some(Read::Repair | Read::Refresh))
        )
    {
        (RowKey::Loading(HistoryEdge::Inside), Row::Loading)
    } else {
        (RowKey::Greeting, Row::Greeting)
    }
}

/// Whether the live preview gives way to the saved answer, now or later.
fn hands_over(threads: &Threads, live: LiveAnswer) -> bool {
    match live.answer {
        Answer::Writing => true,
        Answer::Done => threads.hands_over(live.run),
        Answer::Stopped | Answer::BrokeOff | Answer::Stored => false,
    }
}

/// Adds `row`, under a heading for its `day` when that's the first of it.
fn push_dated(
    rows: &mut Vec<(RowKey, Row)>,
    days: &mut HashSet<Day>,
    day: Day,
    row: (RowKey, Row),
) {
    if days.insert(day) {
        rows.push((RowKey::Day(day), Row::Day));
    }
    rows.push(row);
}

/// Counts a stored work group into the last row, when that is its run's stored work row. The
/// row is keyed by its newest event, which an older page never changes.
fn fold_work(rows: &mut Vec<(RowKey, Row)>, group: &[PageEvent], threads: &Threads) -> bool {
    let Some((key, Row::Work(work))) = rows.last_mut() else {
        return false;
    };
    let Some((first, last)) = &mut work.events else {
        return false;
    };
    if work.run != group[0].run.unwrap_or_default() {
        return false;
    }
    for event in group {
        work.tally.count(&event.kind);
        if let PageEventKind::NoVisual { scene } = event.kind {
            work.tally.on_screen |= threads.drawing_label(scene) == Text::ThreadDrawingShown;
        }
        if let Some((_, scene)) = super::drawing_group(event)
            && threads.drawing_label(scene) != Text::ThreadDrawingShown
        {
            let preview = threads.drawing_preview(scene);
            drew(&mut work.drawings, RowDrawing { scene, preview });
        }
        *first = (*first).min(event.id);
        *last = (*last).max(event.id);
    }
    *key = RowKey::Event(*last);
    take_drawn_steps(rows, group);
    true
}

/// A row that gains a draw call counts its run's nearest steps-only row before it, which then
/// goes: the store writes a drawing's steps as they commit, ahead of the reply text and calls heard
/// before the draw, but live the draw's row stands where it started. Its event range stays its
/// own, since an opened row lists no steps.
fn take_drawn_steps(rows: &mut Vec<(RowKey, Row)>, group: &[PageEvent]) {
    let draws = group.iter().any(|event| {
        matches!(
            event.kind,
            PageEventKind::ToolCall {
                tool: Tool::Draw,
                ..
            }
        )
    });
    let Some((_, Row::Work(row))) = rows.last().filter(|_| draws) else {
        return;
    };
    let run = row.run;
    let before = rows.len() - 1;
    let Some(at) = rows[..before].iter().rposition(|(_, row)| match row {
        Row::Mine(_) => true,
        Row::Work(work) => work.run == run && work.events.is_some() && !work.tally.lists(),
        _ => false,
    }) else {
        return;
    };
    let (_, Row::Work(steps)) = &rows[at] else {
        return;
    };
    let (drawings, steps) = (steps.drawings, steps.tally);
    rows.remove(at);
    if let Some((_, Row::Work(row))) = rows.last_mut() {
        row.tally.steps = row.tally.steps.saturating_add(steps.steps);
        row.tally.on_screen |= steps.on_screen;
        for drawing in drawings.into_iter().flatten() {
            drew(&mut row.drawings, drawing);
        }
    }
}

/// Adds a drawing to a row's, once, after those before it.
// shortcut: a row keeps its newest four drawings; a run drawing more is rare, so list more if one
// is ever asked for.
fn drew(drawings: &mut [Option<RowDrawing>; MAX_VISIBLE_SCENES], drawing: RowDrawing) {
    if drawings
        .iter()
        .flatten()
        .any(|kept| kept.scene == drawing.scene)
    {
        return;
    }
    if let Some(free) = drawings.iter_mut().find(|place| place.is_none()) {
        *free = Some(drawing);
        return;
    }
    drawings.rotate_left(1);
    drawings[MAX_VISIBLE_SCENES - 1] = Some(drawing);
}

/// The live answer's text parts and work rows, in the order they arrived. An answer with no
/// work is one row, as before work existed.
fn live_rows(rows: &mut Vec<(RowKey, Row)>, answer: LiveAnswer, shown: Option<&Shown>) {
    let groups = shown.map_or(&[][..], |shown| shown.turn.groups());
    let ended = matches!(answer.answer, Answer::Stopped | Answer::BrokeOff);
    let n = |part: usize| u32::try_from(part).unwrap_or(u32::MAX);
    // Only the kept prefix has text: the first part the retention cut shows that, and later
    // parts show none.
    let mut kept = true;
    for part in 0..=groups.len() {
        let last = part == groups.len();
        let (text, cut) = shown.map_or(("", false), |shown| shown.part(part));
        let text = kept && (cut || !text.is_empty());
        kept &= !cut;
        if groups.is_empty() || text || (last && ended) {
            let key = part
                .checked_sub(1)
                .map_or(RowKey::Answer(answer.run), |after| {
                    RowKey::AnswerAfter(answer.run, n(after))
                });
            let state = if last { answer.answer } else { Answer::Stored };
            rows.push((key, Row::Kumo(state)));
        }
        if let Some((_, group)) = groups.get(part) {
            let row = WorkRow {
                run: answer.run,
                tally: group.tally(),
                now: group.running().filter(|_| answer.answer == Answer::Writing),
                opens: ended
                    && part + 1 == groups.len()
                    && shown.is_some_and(|shown| shown.turn.ends_with_work()),
                events: None,
                drawings: [None; MAX_VISIBLE_SCENES],
            };
            rows.push((RowKey::Work(answer.run, n(part)), Row::Work(row)));
        }
    }
}

fn is_mine(kind: &PageEventKind) -> bool {
    matches!(
        kind,
        PageEventKind::User
            | PageEventKind::HeldTurn { .. }
            | PageEventKind::FailedUser
            | PageEventKind::FailedHeldTurn { .. }
            | PageEventKind::ConnectionFailed { .. }
            | PageEventKind::Repeated { .. }
            | PageEventKind::FailedLocal { .. }
    )
}

/// What the newest message's page offers: one that never left, or was refused with no cause to fix,
/// is tried again, and one that may have been read is asked again. A repeat carries no screenshot, whatever its hold held.
fn repeat(kind: &PageEventKind) -> Option<RepeatHow> {
    let failure = match kind {
        PageEventKind::ConnectionFailed { failure, .. } => Some(*failure),
        PageEventKind::FailedLocal { failure } => *failure,
        PageEventKind::FailedUser | PageEventKind::FailedHeldTurn { .. } => None,
        _ => return None,
    };
    RepeatHow::offered(failure)
}

fn project_event(
    event: &PageEvent,
    newest: Option<EventId>,
    facts: &impl Fn(&PageEvent) -> MineFacts,
) -> Option<(RowKey, Row)> {
    let (delivery, cause) = match event.kind {
        PageEventKind::User | PageEventKind::HeldTurn { .. } => (Delivery::Sent, None),
        PageEventKind::FailedUser | PageEventKind::FailedHeldTurn { .. } => {
            (Delivery::Failed(None), None)
        }
        PageEventKind::ConnectionFailed { failure, .. } => (
            Delivery::Failed(Some(failure.delivery)),
            Some(failure.cause),
        ),
        PageEventKind::Repeated { failure, .. } | PageEventKind::FailedLocal { failure } => (
            Delivery::Failed(failure.map(|failure| failure.delivery)),
            failure.map(|failure| failure.cause),
        ),
        PageEventKind::AssistantText => {
            return Some((RowKey::Event(event.id), Row::Kumo(Answer::Stored)));
        }
        PageEventKind::Issue { draft } => {
            return Some((
                RowKey::Notice(Notice::Issue, Some(event.id)),
                Row::Issue(draft),
            ));
        }
        PageEventKind::TaskDeleted => {
            return Some((
                RowKey::Notice(Notice::TaskDeleted, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::ModelChanged { .. } => {
            return Some((
                RowKey::Notice(Notice::ModelChanged, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::TaskStopped { .. } => {
            return Some((
                RowKey::Notice(Notice::TaskStopped, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::TurnsLeftOut => {
            return Some((
                RowKey::Notice(Notice::TurnsLeftOut, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::OlderLeftOut => {
            return Some((
                RowKey::Notice(Notice::OlderLeftOut, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::FellBack { .. } => {
            return Some((
                RowKey::Notice(Notice::FellBack, Some(event.id)),
                Row::Notice,
            ));
        }
        PageEventKind::Note
        | PageEventKind::ToolCall { .. }
        | PageEventKind::SceneStep
        | PageEventKind::NoVisual { .. } => return None,
    };
    let screen = match &event.kind {
        PageEventKind::HeldTurn { screen } | PageEventKind::FailedHeldTurn { screen } => {
            Some(*screen)
        }
        PageEventKind::ConnectionFailed { screen, .. } | PageEventKind::Repeated { screen, .. } => {
            *screen
        }
        _ => None,
    };
    let MineFacts { asking, reason } = facts(event);
    Some((
        RowKey::Event(event.id),
        Row::Mine(Mine {
            delivery,
            cause,
            screen,
            repeat: if newest == Some(event.id) {
                repeat(&event.kind)
            } else {
                None
            },
            asking,
            reason: reason.filter(|_| {
                delivery != Delivery::Sent
                    && matches!(cause, None | Some(HistoryFailureCause::Refused))
            }),
            for_local: matches!(event.kind, PageEventKind::FailedLocal { .. }),
            asked_below: matches!(event.kind, PageEventKind::Repeated { .. }),
            written: event.written,
        }),
    ))
}

#[cfg(test)]
mod tests;
