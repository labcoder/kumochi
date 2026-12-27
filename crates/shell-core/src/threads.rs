//! The threads panel's page state, independent of GPUI and the connection transport.

use std::collections::{HashMap, HashSet, VecDeque};
use std::{cell::RefCell, rc::Rc};

use kumochi_protocol::constants;
use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    DataToBrain, DataToShell, DraftId, EventId, MAX_ISSUE_CARDS, MAX_PAGE_BYTES, MAX_PAGE_ROWS,
    MAX_VISIBLE_SCENES, ModelName, PageEvent, PageEventKind, PageOf, RunId, SceneId, SettingsView,
    TaskSeek, ThreadCursor, ThreadId, ThreadKind, ThreadRow,
};
use kumochi_scene::text::Bounded;

use crate::strings::Text;

mod cards;
pub use cards::{Entry as IssueEntry, Feedback as IssueFeedback};
pub mod chat;
mod preview;
pub use preview::{DrawingKey, Preview, StoredDrawing};
mod rename;
pub use rename::Rename;
mod task_window;
pub use task_window::{Paging, Turn};
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod tests;

const HISTORY_ROWS: usize = 4 * MAX_PAGE_ROWS;
const HISTORY_TEXT_BYTES: usize = 4 * MAX_PAGE_BYTES;

fn drawing_group(event: &PageEvent) -> Option<(RunId, SceneId)> {
    match (&event.kind, event.run) {
        (&PageEventKind::NoVisual { scene }, Some(run))
            if run.0 != 0
                && event.text.is_empty()
                && !event.cut
                && scene.0 != 0
                && i64::try_from(scene.0).is_ok() =>
        {
            Some((run, scene))
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HistoryEdge {
    Older,
    Inside,
    Newer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryAnchor {
    pub event: EventId,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainHistoryInvalidation {
    CommittedClear,
    UnconfirmedClear,
}

#[derive(Default)]
struct HistoryWindow {
    after: Option<EventId>,
    reading: WindowReading,
    refresh: Option<EventId>,
    note: Option<PendingNote>,
    failed: Option<Read>,
}

#[derive(Default)]
enum WindowReading {
    #[default]
    Following,
    EdgeOnly,
    Anchored(EventId),
}

fn history_fit<'a>(rows: impl Iterator<Item = &'a PageEvent>) -> usize {
    let mut bytes = 0;
    rows.take(HISTORY_ROWS)
        .take_while(|event| {
            bytes += event.text.len();
            bytes <= HISTORY_TEXT_BYTES
        })
        .count()
}

struct PendingNote {
    request: Option<u32>,
    note: ScreenNote,
}

impl HistoryWindow {
    fn next_read(&self) -> Option<Read> {
        if self
            .note
            .as_ref()
            .is_some_and(|note| note.request.is_none())
        {
            return Some(Read::NoteAnchor);
        }
        self.refresh.map(Read::WindowRefresh)
    }

    fn take_note(&mut self, request: u32) -> Option<ScreenNote> {
        if self.note.as_ref()?.request != Some(request) {
            return None;
        }
        self.note.take().map(|pending| pending.note)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Browse,
    Chat,
}

#[derive(Debug)]
struct ReadSlot {
    request: u32,
    view: View,
    discard_page: bool,
    kind: SlotKind,
}

/// What a read slot waits for. A stored drawing's request is ended only by its own parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotKind {
    Read,
    Preview,
}

#[derive(Debug, Default)]
struct Reads {
    counter: u32,
    pending: Vec<ReadSlot>,
    cards: cards::Cards,
    /// The one stored drawing asked for again, across both views.
    previews: preview::Previews,
    issue_confirmations: [Option<(DraftId, std::rc::Weak<std::cell::Cell<bool>>)>; 2],
    exhausted: bool,
}

impl Reads {
    fn admit(&mut self, view: View) -> Option<u32> {
        if self.pending.len() == kumochi_protocol::message::MAX_PENDING_PAGES {
            return None;
        }
        let Some(request) = self.counter.checked_add(1) else {
            self.exhausted = true;
            return None;
        };
        self.counter = request;
        self.pending.push(ReadSlot {
            request,
            view,
            discard_page: false,
            kind: SlotKind::Read,
        });
        Some(request)
    }

    /// A page, list or card read's slot; a stored drawing's is never one.
    fn slot(&self, request: u32, view: View) -> Option<usize> {
        self.slot_of(request, view, SlotKind::Read)
    }

    fn slot_of(&self, request: u32, view: View, kind: SlotKind) -> Option<usize> {
        self.pending
            .iter()
            .position(|slot| slot.request == request && slot.view == view && slot.kind == kind)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    First,
    More,
    Newer,
    NoteAnchor,
    WindowRefresh(EventId),
    Repair,
    /// The newest page, replacing every cached row, so older ones reload through pagination.
    Refresh,
    Renamed(PageAt),
}

/// Where a row's page starts, so a rename reads that page again: a thread page's cursor, or the
/// seek of the task page that held it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageAt {
    Threads(Option<ThreadCursor>),
    Tasks(TaskSeek),
}

impl Read {
    fn reads_tail(self) -> bool {
        matches!(self, Self::First | Self::Repair | Self::Refresh)
    }
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    request: u32,
    thread: Option<ThreadId>,
    revision: u64,
    read: Read,
    /// A run state or `ThreadsChanged` arrived while this list read was in flight.
    stale: bool,
    /// The run states heard when this read was sent.
    heard: u64,
    after: Option<ThreadCursor>,
    /// Where a task page read starts; none for any other read.
    seek: Option<TaskSeek>,
    proves: Option<RunId>,
}

struct PendingRename {
    after: PageAt,
    /// A page can match only if all outstanding submissions agree on one known title.
    single_target: Option<String>,
    /// The one list read that was already in flight when this rename was queued.
    prior_request: Option<u32>,
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum SearchError {
    #[error("the search is too long for a data frame")]
    TooLong,
}

/// A line the shell adds to one conversation and never stores: said once when the default
/// model starts or stops taking a hold's picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenNote {
    pub thread: ThreadId,
    /// The newest stored event when it was said, which it follows; none in an empty conversation.
    pub after: Option<EventId>,
    /// Which of the two lines: `model` takes the picture, or doesn't.
    pub text: Text,
    pub model: ModelName,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the panel and its reads, not a state machine"
)]
pub struct Threads {
    pub settings: Option<SettingsView>,
    pub rows: Vec<ThreadRow>,
    pub next: Option<ThreadCursor>,
    pub open: Option<ThreadId>,
    /// Newest first; stored event ids remain distinct, even within one run.
    pub events: Vec<PageEvent>,
    pub before: Option<EventId>,
    window: Option<HistoryWindow>,
    cleared_main: Option<ThreadId>,
    pub listed: bool,
    pub loaded: bool,
    pub proven: Option<RunId>,
    settled: Option<RunId>,
    pub search_error: Option<SearchError>,
    /// The last read failed; cleared by the next page that lands.
    pub failed: bool,
    /// Threads whose delete is unanswered; they show as deleting and can't be chosen.
    pub deleting: Vec<ThreadId>,
    /// Every delete slot is held, so no other thread can be deleted yet.
    pub deletes_full: bool,
    /// The last delete answered that nothing changed; cleared by the next confirm.
    pub delete_failed: bool,
    /// The open conversation's one line that isn't stored; see [`Self::screen_sees`].
    screen_note: Option<ScreenNote>,
    /// The note for what the default model last did with a hold's picture; none until it has
    /// said.
    pub sees: Option<Text>,
    /// A line someone could see was taken back: the next answer is said even if it's no change.
    screen_owed: bool,
    #[cfg(debug_assertions)]
    pub fixture_engine: bool,
    /// The scenes on screen now, so their stored steps say so.
    pub drawn: [Option<SceneId>; MAX_VISIBLE_SCENES],
    connected: bool,
    /// Pages are read only while the panel is shown.
    shown: bool,
    search: Option<String>,
    reads: Rc<RefCell<Reads>>,
    view: View,
    list_revision: u64,
    event_revision: u64,
    list_pending: Option<Pending>,
    event_pending: Option<Pending>,
    list_needed: Option<Read>,
    event_needed: Option<Read>,
    deferred_search: Option<u64>,
    cached: HashMap<ThreadId, ThreadRow>,
    /// Threads whose row was read on this connection.
    fresh: HashSet<ThreadId>,
    /// Threads a run state moved since a list read showed them, with the run states heard by then.
    moved: HashMap<ThreadId, u64>,
    /// The run states heard so far.
    run_states: u64,
    pages: HashMap<ThreadId, PageAt>,
    reread: VecDeque<PageAt>,
    /// Task IDs whose cached title may not be current. At most `MAX_PAGE_ROWS` are active: they
    /// hold a page cursor and cost a reread per notice. Any other ID is kept bare (`None`), as is
    /// every ID once the query changes or the view is left: the words and cursor go, not the
    /// uncertainty. A bare ID costs no reads, and the IDs are bounded by the renamed live tasks
    /// whose rows `cached` already keeps; `deleted` and `disconnected` clear them.
    unconfirmed: HashMap<ThreadId, Option<PendingRename>>,
    /// Browse reads its list as task pages, one shown at a time; none for every other list.
    tasks: Option<task_window::TaskWindow>,
}

impl std::fmt::Debug for Threads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Threads")
            .field("rows", &self.rows.len())
            .field("open", &self.open)
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl Threads {
    pub fn begin_issue_confirmation(&mut self, draft: DraftId, live: &Rc<std::cell::Cell<bool>>) {
        self.retire_issue_confirmation();
        self.reads.borrow_mut().issue_confirmations[match self.view {
            View::Browse => 0,
            View::Chat => 1,
        }] = Some((draft, Rc::downgrade(live)));
    }

    pub fn retire_issue_confirmation(&mut self) {
        if let Some((_, live)) = self.reads.borrow_mut().issue_confirmations[match self.view {
            View::Browse => 0,
            View::Chat => 1,
        }]
        .take()
            && let Some(live) = live.upgrade()
        {
            live.set(false);
        }
    }

    pub(crate) fn card_request(
        &mut self,
        drafts: Bounded<DraftId, MAX_ISSUE_CARDS>,
    ) -> Option<DataToBrain> {
        if !self.connected || !self.shown || self.cards_broken() {
            return None;
        }
        let mut reads = self.reads.borrow_mut();
        let request = reads.admit(self.view)?;
        reads.cards.start(request, self.open, &drafts);
        for (draft, live) in reads.issue_confirmations.iter().flatten() {
            if drafts.contains(draft)
                && let Some(live) = live.upgrade()
            {
                live.set(false);
            }
        }
        Some(DataToBrain::IssueCardsRequest { request, drafts })
    }
    pub(crate) fn chat() -> Self {
        Self {
            view: View::Chat,
            ..Self::default()
        }
    }

    pub fn pair() -> (Self, Self) {
        let browse = Self::default();
        let chat = Self {
            reads: Rc::clone(&browse.reads),
            ..Self::chat()
        };
        (browse, chat)
    }

    /// For views that walk a bounded history in both directions.
    pub fn bounded_pair() -> (Self, Self) {
        let (mut browse, mut chat) = Self::pair();
        browse.window = Some(HistoryWindow::default());
        chat.window = Some(HistoryWindow::default());
        (browse, chat)
    }

    /// Like [`Self::bounded_pair`], with Browse reading only tasks, a page at a time, with totals.
    pub fn task_pair() -> (Self, Self) {
        let (mut browse, chat) = Self::bounded_pair();
        browse.tasks = Some(task_window::TaskWindow::default());
        (browse, chat)
    }

    pub fn exhausted(&self) -> bool {
        self.reads.borrow().exhausted
    }

    pub fn cards_broken(&self) -> bool {
        self.reads.borrow().cards.broken
    }

    pub fn issue(&self, draft: DraftId) -> Option<std::cell::Ref<'_, IssueEntry>> {
        if !self.connected || !self.shown || self.cards_broken() {
            return None;
        }
        std::cell::Ref::filter_map(self.reads.borrow(), |reads| {
            reads.cards.entry(self.view, draft)
        })
        .ok()
    }

    pub fn action_state(
        &mut self,
        draft: DraftId,
        version: kumochi_protocol::message::StateVersion,
        state: kumochi_protocol::message::ActionState,
        approval: Option<kumochi_protocol::message::ApprovalRev>,
        request: Option<u64>,
    ) {
        self.reads
            .borrow_mut()
            .cards
            .state(draft, version, state, approval, request);
    }

    pub fn issue_submitted(&mut self, draft: DraftId, request: Option<u64>) {
        self.reads.borrow_mut().cards.submitted(draft, request);
    }

    pub fn issue_scope(&self) -> u64 {
        self.event_revision
    }

    pub fn issue_review_started(&mut self, draft: DraftId, request: u64) {
        self.reads.borrow_mut().cards.review_started(draft, request);
    }

    pub fn issue_review(
        &mut self,
        request: u64,
        card: kumochi_protocol::message::IssueCard,
    ) -> bool {
        self.reads.borrow_mut().cards.review(request, card)
    }

    pub fn cancel_issue_review(&mut self, request: u64, draft: DraftId) {
        self.reads.borrow_mut().cards.cancel_review(request, draft);
    }

    pub fn issue_unavailable(
        &mut self,
        request: u64,
        draft: DraftId,
        kind: kumochi_protocol::message::IssueUnavailableKind,
    ) {
        self.reads
            .borrow_mut()
            .cards
            .unavailable(request, draft, kind);
    }

    pub fn issue_refused(
        &mut self,
        request: u64,
        draft: DraftId,
        version: kumochi_protocol::message::StateVersion,
        approval: Option<kumochi_protocol::message::ApprovalRev>,
        reason: kumochi_protocol::message::IssueRefused,
    ) {
        self.reads
            .borrow_mut()
            .cards
            .refused(request, draft, version, approval, reason);
    }

    fn sync_cards(&mut self) {
        let thread = self.open.filter(|_| self.connected && self.shown);
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if thread.is_some() && self.loaded {
            for event in &self.events {
                if let kumochi_protocol::message::PageEventKind::Issue { draft } = event.kind
                    && seen.insert(draft)
                {
                    ids.push(draft);
                }
            }
        }
        self.reads.borrow_mut().cards.shown(self.view, thread, ids);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn exhaust_for_tests(&mut self) {
        self.reads.borrow_mut().counter = u32::MAX;
    }

    /// `chat`, for the shell's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn chat_for_tests() -> Self {
        Self::chat()
    }

    /// Records which note is true of `model` now, that a hold sends it the screen's picture or
    /// that it can't take one, and leaves it in `thread`'s conversation when that changed. The
    /// first answer leaves none. A change while `thread` isn't the open conversation, or before
    /// that conversation's first page has landed, leaves none and drops the old one: a note
    /// placed before its messages are known would sit above all of them.
    pub fn screen_sees(&mut self, thread: Option<ThreadId>, text: Text, model: &ModelName) -> bool {
        let changed = self.sees.replace(text).is_some_and(|was| was != text);
        let waits = (self.window.as_ref()).is_some_and(|window| window.note.is_some());
        if !changed && (!self.screen_owed || waits) {
            return false;
        }
        let note = thread
            .filter(|thread| self.open == Some(*thread) && self.loaded)
            .map(|thread| ScreenNote {
                thread,
                after: self
                    .events
                    .first()
                    .filter(|_| self.window.is_none())
                    .map(|event| event.id),
                text,
                model: model.clone(),
            });
        // Still owed until it is placed.
        self.screen_owed &= note.is_some() && self.window.is_some();
        if let Some(window) = &mut self.window {
            let changed = self.screen_note.take().is_some() || note.is_some();
            window.note = note.map(|note| PendingNote {
                request: None,
                note,
            });
            changed
        } else {
            self.screen_note = note;
            self.screen_note.is_some()
        }
    }

    /// [`Self::screen_sees`] for a shell that follows its default: `now` is the default's answer,
    /// none while it has none, and `default` its name meanwhile. The newest line never names
    /// another model: one still waiting for its place, or with nothing stored after it, is taken
    /// back. The default's own answer is said in its place, whichever it is.
    pub fn screen_default(
        &mut self,
        thread: Option<ThreadId>,
        now: Option<(Text, &ModelName)>,
        default: Option<&ModelName>,
    ) -> bool {
        let (open, newer) = (self.open, self.has_newer_events());
        let newest = self.events.first().map(|event| event.id);
        let text = now.map(|(text, _)| text);
        let model = now.map(|(_, model)| model).or(default);
        let stale = |note: &ScreenNote| {
            note.text == Text::ScreenNoteCan && model.is_some_and(|model| *model != note.model)
        };
        let waiting = self.window.as_mut().and_then(|window| {
            let taken =
                |note: &ScreenNote| text.is_none_or(|text| text == note.text && stale(note));
            window.note.take_if(|waiting| taken(&waiting.note))
        });
        let placed = self.screen_note.take_if(|note| {
            let followed = newest > note.after || newest == note.after && newer;
            text != Some(Text::ScreenNoteCant)
                && stale(note)
                && !(open == Some(note.thread) && followed)
        });
        // A line of a conversation that isn't open just goes: nothing changed in the one that is.
        self.screen_owed |=
            (placed.as_ref()).is_some_and(|note| open == Some(note.thread) && newest == note.after);
        let unsaid = waiting.map(|waiting| waiting.note.text);
        if let Some(text) = unsaid {
            self.sees = Some(match text {
                Text::ScreenNoteCan => Text::ScreenNoteCant,
                _ => Text::ScreenNoteCan,
            });
        }
        let said = now.is_some_and(|(text, model)| self.screen_sees(thread, text, model));
        said || unsaid.is_some() || placed.is_some()
    }

    pub fn visible_screen_note(&self) -> Option<&ScreenNote> {
        self.screen_note.as_ref().filter(|note| {
            self.window.is_none()
                || (self.open == Some(note.thread)
                    && note
                        .after
                        .is_some_and(|id| self.events.iter().any(|event| event.id == id)))
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_screen_note_for_tests(&mut self, note: ScreenNote) {
        self.screen_note = Some(note);
    }

    /// `apply`, for the shell's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn apply_for_tests(&mut self, message: DataToShell) {
        self.apply(message);
    }

    /// `card_request`, for the shell's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn card_request_for_tests(
        &mut self,
        drafts: Bounded<DraftId, MAX_ISSUE_CARDS>,
    ) -> Option<DataToBrain> {
        self.card_request(drafts)
    }

    pub fn owns_request(&self, request: u32) -> bool {
        let reads = self.reads.borrow();
        [SlotKind::Read, SlotKind::Preview]
            .into_iter()
            .any(|kind| reads.slot_of(request, self.view, kind).is_some())
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.open
            .and_then(|thread| self.rows.iter().position(|row| row.id == thread))
    }

    pub fn can_rename(&self, thread: ThreadId) -> bool {
        self.connected && !self.deleting.contains(&thread)
    }

    pub fn set_settings(&mut self, settings: SettingsView) {
        self.settings = Some(settings);
    }

    /// `thread`'s row while it is current: read on this connection by a list read sent after its
    /// last run state, so its latest run is as the brain last told.
    pub fn current_row(&self, thread: ThreadId) -> Option<&ThreadRow> {
        if self.moved.contains_key(&thread) {
            return None;
        }
        self.fresh_row(thread)
    }

    /// `thread`'s row as read on this connection; none if it wasn't read since connecting.
    pub fn fresh_row(&self, thread: ThreadId) -> Option<&ThreadRow> {
        self.fresh
            .contains(&thread)
            .then(|| self.row(thread))
            .flatten()
    }

    pub fn row(&self, thread: ThreadId) -> Option<&ThreadRow> {
        self.cached
            .get(&thread)
            .or_else(|| self.rows.iter().find(|row| row.id == thread))
    }

    /// The link queued this normalized task title. Reread its page now and on title notices.
    /// After conflicting sends, a matching reply could have preceded both writes.
    pub fn renamed(&mut self, thread: ThreadId, title: &str) {
        let after = self
            .pages
            .get(&thread)
            .copied()
            .unwrap_or(PageAt::Threads(None));
        let previous = self.unconfirmed.remove(&thread);
        let holding = self.unconfirmed.values().flatten().count();
        let pending = (self.shown && holding < MAX_PAGE_ROWS).then(|| PendingRename {
            after,
            single_target: match previous {
                None => Some(title.to_owned()),
                Some(active) => active
                    .and_then(|rename| rename.single_target)
                    .filter(|known| known == title),
            },
            prior_request: self.list_pending.map(|pending| pending.request),
        });
        self.unconfirmed.insert(thread, pending);
        if self.shown && !self.reread.contains(&after) {
            self.reread.push_back(after);
        }
    }

    pub fn online(&self) -> bool {
        self.connected
    }

    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// The words the list was last searched for, trimmed; none while it lists everything.
    pub fn query(&self) -> Option<&str> {
        self.search.as_deref()
    }

    pub fn listing(&self) -> bool {
        self.list_pending.is_some() || self.list_needed.is_some() || !self.reread.is_empty()
    }

    pub fn reading(&self) -> bool {
        self.event_pending.is_some()
            || self.event_needed.is_some()
            || self
                .window
                .as_ref()
                .and_then(HistoryWindow::next_read)
                .is_some()
    }

    pub fn history_revision(&self) -> u64 {
        self.event_revision
    }

    /// Stored conversation rows, oldest first. Adjacent drawing markers in the same group
    /// use the newest event as their row, so loading older markers keeps its key.
    pub fn history_rows(&self) -> impl Iterator<Item = &PageEvent> {
        self.history_groups().map(|group| &group[0])
    }

    /// The history rows' events, oldest row first: one drawing's steps share a row.
    pub fn history_groups(&self) -> impl Iterator<Item = &[PageEvent]> {
        self.events
            .chunk_by(|left, right| {
                drawing_group(left).is_some_and(|group| drawing_group(right) == Some(group))
            })
            .rev()
    }

    pub fn connected(&mut self) {
        self.retire_issue_confirmation();
        #[cfg(debug_assertions)]
        {
            self.fixture_engine = false;
        }
        self.connected = true;
        self.cleared_main = None;
        self.proven = None;
        self.settled = None;
        self.refresh();
        self.event_revision = self.event_revision.wrapping_add(1);
        self.event_needed = self.open.map(|_| Read::First);
        self.loaded = false;
        if let Some(window) = &mut self.window {
            window.failed = None;
        }
        self.sync_cards();
    }

    /// The panel opened: reads start again, from a fresh first page.
    pub fn show(&mut self) {
        self.shown = true;
        self.refresh();
        self.sync_cards();
    }

    pub fn show_for(&mut self, thread: Option<ThreadId>) {
        self.select(thread);
        self.show();
    }

    pub fn follow(&mut self, thread: Option<ThreadId>) -> bool {
        if self.open == thread {
            return false;
        }
        self.select(thread);
        true
    }

    /// Takes the scenes on screen now: true when a loaded step's label changes with them.
    pub fn follow_drawn(&mut self, drawn: [Option<SceneId>; MAX_VISIBLE_SCENES]) -> bool {
        if self.drawn == drawn {
            return false;
        }
        let old = std::mem::replace(&mut self.drawn, drawn);
        self.events.iter().any(|event| {
            matches!(event.kind, PageEventKind::NoVisual { scene }
                if old.contains(&Some(scene)) != drawn.contains(&Some(scene)))
        })
    }

    /// A stored drawing step's label: whether its scene is on screen now.
    pub fn drawing_label(&self, scene: SceneId) -> Text {
        if self.drawn.contains(&Some(scene)) {
            Text::ThreadDrawingShown
        } else {
            Text::ThreadNoVisual
        }
    }

    /// The view left but keeps its open thread: nothing more is read until it shows again, and
    /// the open thread's history and reading window stay for its return.
    pub fn pause(&mut self) {
        self.shown = false;
        self.reread.clear();
        self.forget_rename_pages();
    }

    fn forget_rename_pages(&mut self) {
        for rename in self.unconfirmed.values_mut() {
            *rename = None;
        }
    }

    /// The panel closed: nothing more is read until it opens.
    pub fn hide(&mut self) {
        self.pause();
        self.select(None);
    }

    pub fn disconnected(&mut self) {
        self.retire_issue_confirmation();
        let mut reads = self.reads.borrow_mut();
        reads.pending.clear();
        reads.previews.revoke();
        for (_, live) in reads.issue_confirmations.iter().flatten() {
            if let Some(live) = live.upgrade() {
                live.set(false);
            }
        }
        reads.cards.clear();
        if reads.exhausted {
            reads.counter = 0;
            reads.exhausted = false;
        }
        drop(reads);
        self.fresh.clear();
        self.moved.clear();
        #[cfg(debug_assertions)]
        {
            self.fixture_engine = false;
        }
        self.connected = false;
        self.cleared_main = None;
        self.proven = None;
        self.settled = None;
        self.list_pending = None;
        self.event_pending = None;
        self.list_needed = None;
        self.event_needed = None;
        if let Some(window) = &mut self.window {
            *window = HistoryWindow::default();
        }
        self.deferred_search = None;
        self.reread.clear();
        self.unconfirmed.clear();
        self.forget_tasks();
    }

    pub fn refresh(&mut self) {
        self.restart_tasks();
        self.reread.clear();
        self.deferred_search = None;
        self.list_revision = self.list_revision.wrapping_add(1);
        self.list_needed = self.search_error.is_none().then_some(Read::First);
    }

    pub fn search(&mut self, words: &str) {
        let search = (!words.trim().is_empty()).then(|| words.trim().to_owned());
        if self.search == search {
            return;
        }
        let page = if self.tasks.is_some() {
            task_window::widest(search.clone())
        } else {
            PageOf::Threads {
                search: search.clone(),
                after: Some(ThreadCursor {
                    updated_ms: i64::MAX,
                    id: ThreadId(u64::MAX),
                    rank_bits: u64::MAX,
                }),
            }
        };
        let candidate = DataToBrain::PageRequest {
            request: u32::MAX,
            page,
        };
        self.search_error = frame::encode(&candidate, Pipe::Data)
            .is_err()
            .then_some(SearchError::TooLong);
        self.search = search;
        self.rows.clear();
        self.pages.clear();
        self.forget_rename_pages();
        self.next = None;
        self.listed = false;
        self.forget_tasks();
        self.refresh();
    }

    pub fn defer_search(&mut self, words: &str) -> u64 {
        self.search(words);
        self.deferred_search = Some(self.list_revision);
        self.list_revision
    }

    pub fn finish_search(&mut self, revision: u64) {
        if self.deferred_search == Some(revision) {
            self.deferred_search = None;
        }
    }

    pub fn select(&mut self, thread: Option<ThreadId>) {
        self.retire_issue_confirmation();
        self.reads.borrow_mut().previews.revoke_view(self.view);
        self.open = thread;
        self.proven = None;
        self.settled = None;
        self.events.clear();
        self.before = None;
        if let Some(window) = &mut self.window {
            *window = HistoryWindow::default();
        }
        self.screen_owed = false;
        self.loaded = thread.is_some() && self.cleared_main == thread;
        self.event_revision = self.event_revision.wrapping_add(1);
        self.event_needed = thread.map(|_| Read::First);
        self.sync_cards();
    }

    fn discard_event_page(&mut self) {
        let mut reads = self.reads.borrow_mut();
        if let Some(pending) = self.event_pending.take()
            && let Some(at) = reads.slot(pending.request, self.view)
        {
            reads.pending[at].discard_page = true;
        }
    }

    /// Invalidates both history views for a committed or unanswered Clear. A fresh tail read
    /// still accounts for later writes; a retired request keeps its slot until its reply.
    pub fn invalidate_main_history(&mut self, main: ThreadId, why: MainHistoryInvalidation) {
        let mut reads = self.reads.borrow_mut();
        reads.cards.discard_thread(main);
        reads.previews.revoke_thread(main);
        drop(reads);
        self.cleared_main = (self.window.is_some()
            && why == MainHistoryInvalidation::CommittedClear)
            .then_some(main);
        if self
            .event_pending
            .is_some_and(|pending| pending.thread == Some(main))
        {
            self.discard_event_page();
        }
        if self
            .screen_note
            .as_ref()
            .is_some_and(|note| note.thread == main)
        {
            self.screen_note = None;
        }
        if self.open == Some(main) {
            self.select(Some(main));
            self.failed = false;
        }
    }

    /// `thread` was hidden or removed: its row, its open messages and every read in flight
    /// about it go, so no reply sent before the brain hid it lands.
    pub fn deleted(&mut self, thread: ThreadId) {
        self.reads.borrow_mut().previews.revoke_thread(thread);
        self.cached.remove(&thread);
        self.pages.remove(&thread);
        self.unconfirmed.remove(&thread);
        let at = self.rows.iter().position(|row| row.id == thread);
        let row = at.map(|at| self.rows.remove(at));
        self.task_deleted(row.as_ref());
        if self.shown
            && let Some(Pending {
                revision,
                read: Read::Renamed(after),
                ..
            }) = self.list_pending
            && revision == self.list_revision
            && !self.reread.contains(&after)
        {
            self.reread.push_front(after);
        }
        self.list_revision = self.list_revision.wrapping_add(1);
        if self.list_pending.is_some() && self.list_needed.is_none() {
            self.list_needed = Some(Read::Repair);
        }
        if self.open == Some(thread) {
            self.select(None);
        }
    }

    pub fn more_threads(&mut self) {
        if self.next.is_some() && !self.listing() {
            self.list_needed = Some(Read::More);
        }
    }

    pub fn older_events(&mut self) {
        if self.before.is_some() && !self.reading() {
            self.event_needed = Some(Read::More);
        }
    }

    pub fn has_newer_events(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|window| window.after.is_some())
    }

    pub fn history_scrolled(&mut self, edge: HistoryEdge) -> bool {
        let Some(window) = &mut self.window else {
            return false;
        };
        window.reading = if edge == HistoryEdge::Newer && window.after.is_none() {
            WindowReading::Following
        } else {
            WindowReading::EdgeOnly
        };
        self.page_at(edge)
    }

    fn page_at(&mut self, edge: HistoryEdge) -> bool {
        if self.reading() {
            return false;
        }
        match edge {
            HistoryEdge::Older => self.older_events(),
            HistoryEdge::Newer if self.has_newer_events() => {
                self.event_needed = Some(Read::Newer);
            }
            HistoryEdge::Newer | HistoryEdge::Inside => {}
        }
        self.reading()
    }

    /// The view supplies a real visible event and its offset, never an edge sentinel.
    pub fn history_anchor(&self, anchor: HistoryAnchor) -> Option<HistoryAnchor> {
        self.events
            .iter()
            .any(|event| event.id == anchor.event)
            .then_some(anchor)
    }

    pub fn settled(&mut self, thread: ThreadId, run: RunId) {
        if self.open == Some(thread) {
            self.settled = Some(run);
        }
    }

    /// Whether `run`'s live preview gives way to its saved answer, now or once its page lands.
    fn hands_over(&self, run: RunId) -> bool {
        self.settled == Some(run)
    }

    /// `thread`'s stored events changed with no run frame: its open page is read again, and the
    /// reply replaces every cached row, so none stays as it was before the change.
    pub fn events_changed(&mut self, thread: ThreadId) {
        self.main_history_may_have_changed(thread);
        if self.open == Some(thread) && self.event_needed != Some(Read::First) {
            self.event_needed = Some(Read::Refresh);
        }
    }

    pub fn run_state(&mut self, thread: ThreadId) {
        self.run_states += 1;
        self.moved.insert(thread, self.run_states);
        self.main_history_may_have_changed(thread);
        // shortcut: Stop and failure are told before their outcome is written, so this read can
        // miss it until the next RunState; refresh on the store's ack if that shows.
        if self.open == Some(thread)
            && !matches!(self.event_needed, Some(Read::First | Read::Refresh))
        {
            self.event_needed = Some(Read::Repair);
        }
        if self.searching() {
            return;
        }
        // The read in flight may predate this change, so it earns one more read when it lands.
        if let Some(pending) = &mut self.list_pending {
            pending.stale = true;
            return;
        }
        // A stopped task's note reads its row's latest run, and a task page counts every row's
        // state, so then even the first row is read again.
        if self.list_needed.is_none()
            && ((self.view == View::Chat && self.names_stopped_tasks())
                || self.tasks.is_some()
                || self.rows.first().is_none_or(|row| row.id != thread))
        {
            self.list_needed = Some(Read::Repair);
        }
    }

    fn main_history_may_have_changed(&mut self, thread: ThreadId) {
        if self.cleared_main == Some(thread) {
            self.cleared_main = None;
        }
    }

    /// The brain announced a committed change, whoever wrote it: the list is read again, or the
    /// read in flight earns one more, and so is the page of every active rename no page has
    /// confirmed, since its earlier reread may have beaten the commit. A rename that can't be
    /// confirmed (two different titles were queued) is read again on every notice while shown.
    pub fn changed(&mut self) {
        for rename in self.unconfirmed.values().flatten() {
            if !self.reread.contains(&rename.after) {
                self.reread.push_back(rename.after);
            }
        }
        // A ranked search isn't read again for others' changes, only for its renames.
        if self.searching() {
            return;
        }
        if let Some(pending) = &mut self.list_pending {
            pending.stale = true;
            return;
        }
        if self.list_needed.is_none() {
            self.list_needed = Some(Read::Repair);
        }
    }

    /// Marks requests in flight before handing them to the nonblocking sender. A failed send
    /// disconnects this state; changing a query or selection never frees an unanswered slot.
    pub fn requests(&mut self) -> Vec<DataToBrain> {
        if !self.connected || !self.shown || self.cards_broken() {
            return Vec::new();
        }
        if self.reads.borrow_mut().cards.take_refresh(self.view)
            && self.open.is_some()
            && !matches!(self.event_needed, Some(Read::First | Read::Refresh))
        {
            self.event_needed = Some(Read::Repair);
        }
        let mut requests: Vec<_> = self.list_request().into_iter().collect();
        requests.extend(self.request_event_page());
        requests.extend(self.card_requests());
        requests
    }

    /// The displayed issue cards still to read, a batch per free read slot.
    fn card_requests(&mut self) -> Vec<DataToBrain> {
        let mut requests = Vec::new();
        loop {
            let ids = self.reads.borrow().cards.wanted(self.view);
            if ids.is_empty() {
                break;
            }
            let drafts = Bounded::new(ids).expect("card selection is bounded to sixteen");
            let Some(request) = self.card_request(drafts) else {
                break;
            };
            requests.push(request);
        }
        requests
    }

    /// Admits only the conversation page.
    pub(crate) fn main_history_request(&mut self) -> Option<DataToBrain> {
        if self.connected && self.shown {
            self.request_event_page()
        } else {
            None
        }
    }

    /// A pump's reads: Browse's list, then the open thread's page, its displayed issue cards, then
    /// the stored drawing it asked for.
    pub(crate) fn pump_requests(&mut self) -> Vec<DataToBrain> {
        let lists = (self.view == View::Browse || self.names_stopped_tasks())
            && self.connected
            && self.shown;
        let list = lists.then(|| self.list_request()).flatten();
        let mut requests: Vec<_> = list
            .into_iter()
            .chain(self.main_history_request())
            .collect();
        requests.extend(self.card_requests());
        requests.extend(self.preview_request());
        requests
    }

    /// Kumo's loaded history holds a stopped task's note, which names that task from the list.
    // shortcut: only Kumo's first list page is read, so a task past it reads unnamed with no Carry
    // on; read the note's task by id if that shows.
    fn names_stopped_tasks(&self) -> bool {
        self.events
            .iter()
            .any(|event| matches!(event.kind, PageEventKind::TaskStopped { .. }))
    }

    fn list_request(&mut self) -> Option<DataToBrain> {
        // A search too long to send claims no slot: nothing would answer it.
        if self.list_pending.is_some()
            || self.deferred_search.is_some()
            || self.search_error.is_some()
            || self.tasks_held()
        {
            return None;
        }
        let renamed = self.reread.front().copied();
        let read = renamed.map(Read::Renamed).or(self.list_needed)?;
        let request = self.reads.borrow_mut().admit(self.view)?;
        // Retry owes a failed rename's reread too, so the queue it came from is the one taken.
        if renamed.is_some() {
            self.reread.pop_front();
        } else {
            self.list_needed = None;
        }
        let after = match read {
            Read::More => self.next,
            Read::Renamed(PageAt::Threads(after)) => after,
            Read::Renamed(PageAt::Tasks(_))
            | Read::First
            | Read::Repair
            | Read::Refresh
            | Read::Newer
            | Read::NoteAnchor
            | Read::WindowRefresh(_) => None,
        };
        let (page, seek) = match self.task_page(read) {
            Some((page, seek)) => (page, Some(seek)),
            None => (
                PageOf::Threads {
                    search: self.search.clone(),
                    after,
                },
                None,
            ),
        };
        self.list_pending = Some(Pending {
            request,
            thread: None,
            revision: self.list_revision,
            read,
            stale: false,
            heard: self.run_states,
            after,
            seek,
            proves: None,
        });
        Some(DataToBrain::PageRequest { request, page })
    }

    fn request_event_page(&mut self) -> Option<DataToBrain> {
        if self.event_pending.is_some() {
            return None;
        }
        let thread = self.open?;
        let read = self
            .event_needed
            .or_else(|| self.window.as_ref().and_then(HistoryWindow::next_read))?;
        let request = self.reads.borrow_mut().admit(self.view)?;
        self.event_needed = None;
        if let Some(window) = &mut self.window {
            match read {
                Read::NoteAnchor => {
                    if let Some(note) = &mut window.note {
                        note.request = Some(request);
                    }
                }
                Read::WindowRefresh(_) => window.refresh = None,
                _ => {}
            }
        }
        self.event_pending = Some(Pending {
            request,
            thread: Some(thread),
            revision: self.event_revision,
            read,
            stale: false,
            heard: self.run_states,
            after: None,
            seek: None,
            proves: if matches!(
                read,
                Read::First | Read::Repair | Read::Refresh | Read::Newer
            ) {
                self.settled
            } else {
                None
            },
        });
        Some(DataToBrain::PageRequest {
            request,
            page: match read {
                Read::Newer => PageOf::EventsAfter {
                    thread,
                    after: self
                        .window
                        .as_ref()
                        .and_then(|window| window.after)
                        .expect("a newer read has a cursor"),
                },
                Read::WindowRefresh(before) => PageOf::Events {
                    thread,
                    before: Some(before),
                },
                _ => PageOf::Events {
                    thread,
                    before: self.before.filter(|_| read == Read::More),
                },
            },
        })
    }

    /// Applies a page frame and returns its credit: the whole frame, used or dropped, since the
    /// brain counted all of it against the window.
    pub fn receive(&mut self, message: DataToShell, bytes: u32) -> u32 {
        self.apply_sized(message, bytes);
        bytes
    }

    /// Asks again for a stored drawing the open history names; the pump sends the request in a
    /// read slot pages share. False while it can't be asked: not connected, its thread being
    /// deleted or cleared, not a drawing of the open history, or already asked.
    pub fn ask_drawing(&mut self, scene: SceneId) -> bool {
        let Some(thread) = self.open else {
            return false;
        };
        if !self.connected
            || !self.names_drawing(DrawingKey { thread, scene })
            || self.deleting.contains(&thread)
            || self.cleared_main == Some(thread)
        {
            return false;
        }
        let key = DrawingKey { thread, scene };
        let mut reads = self.reads.borrow_mut();
        if reads.previews.asks(key) {
            return false;
        }
        reads.previews.ask(key, self.view);
        true
    }

    /// Whether the open history still names `key`'s drawing: a Latest page can replace its row
    /// while an ask waits for a read slot, without changing the visit or thread.
    fn names_drawing(&self, key: DrawingKey) -> bool {
        self.open == Some(key.thread)
            && self
                .events
                .iter()
                .any(|event| drawing_group(event).is_some_and(|(_, named)| named == key.scene))
    }

    /// The id of the ask still coming or ready to show, from either history.
    pub fn drawing_ask(&self) -> Option<u32> {
        self.reads.borrow().previews.active_id()
    }

    /// The asked drawing's thread, while this history asked it and still has that thread open.
    pub fn asked_drawing(&self) -> Option<ThreadId> {
        let thread = self.reads.borrow().previews.asked_in(self.view)?;
        (self.open == Some(thread)).then_some(thread)
    }

    /// The asked drawing's request, in a read slot of its own, once one is free and its row is
    /// still named.
    fn preview_request(&mut self) -> Option<DataToBrain> {
        if !self.connected {
            return None;
        }
        let mut reads = self.reads.borrow_mut();
        let key = reads.previews.unsent(self.view)?;
        if !self.names_drawing(key) {
            reads.previews.revoke();
            return None;
        }
        let request = reads.admit(self.view)?;
        if let Some(slot) = reads.pending.last_mut() {
            slot.kind = SlotKind::Preview;
        }
        reads.previews.sent(request);
        Some(DataToBrain::ScenePreviewRequest {
            request,
            thread: key.thread,
            scene: key.scene,
        })
    }

    /// What the open history's drawing `scene` shows while it is the one asked for, and that
    /// ask's id.
    pub fn drawing_preview(&self, scene: SceneId) -> Option<(Preview, u32)> {
        let thread = self.open?;
        self.reads
            .borrow()
            .previews
            .shown(DrawingKey { thread, scene })
    }

    /// The whole stored log, once, for the drawing owner to show.
    pub fn take_drawing(&mut self) -> Option<StoredDrawing> {
        self.reads.borrow_mut().previews.take()
    }

    /// The request whose drawing may be shown now; the drawing owner ends any other.
    pub fn wanted_drawing(&self) -> Option<u32> {
        self.reads.borrow().previews.wanted()
    }

    /// The drawing owner couldn't show `request`.
    pub fn drawing_failed(&mut self, request: u32) {
        self.reads.borrow_mut().previews.failed(request);
    }

    /// Hide, Esc, an erase or the host's loss: the asked drawing goes, from either view.
    pub fn dismiss_drawing(&mut self) {
        self.reads.borrow_mut().previews.revoke();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn apply(&mut self, message: DataToShell) {
        self.apply_sized(message, 0);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the data frame router lists every message kind"
    )]
    fn apply_sized(&mut self, message: DataToShell, bytes: u32) {
        if let DataToShell::ScenePreview {
            request,
            thread,
            part,
        } = &message
        {
            let mut reads = self.reads.borrow_mut();
            if let Some(at) = reads.slot_of(*request, self.view, SlotKind::Preview)
                && reads.previews.part(*request, *thread, part, bytes)
            {
                reads.pending.remove(at);
            }
            drop(reads);
            let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
            drop(kumochi_scene::deferred::Deferred::new(message, bytes));
            return;
        }
        if let DataToShell::IssueCardRead { request, card } = message {
            self.reads.borrow_mut().cards.full(request, card);
            return;
        }
        if let DataToShell::IssueCardsDone { request, .. } = &message {
            let mut reads = self.reads.borrow_mut();
            if let Some(at) = reads.slot(*request, self.view)
                && reads.cards.pending(*request)
            {
                reads.pending.remove(at);
                reads.cards.done(*request);
            }
            return;
        }
        if let DataToShell::ThreadList { request, .. }
        | DataToShell::TaskPage { request, .. }
        | DataToShell::Page { request, .. }
        | DataToShell::PageFailed { request } = &message
        {
            let mut reads = self.reads.borrow_mut();
            let Some(at) = reads.slot(*request, self.view) else {
                return;
            };
            if reads.pending[at].discard_page {
                if matches!(
                    &message,
                    DataToShell::Page { .. } | DataToShell::PageFailed { .. }
                ) {
                    reads.pending.remove(at);
                }
                return;
            }
            let pending = match &message {
                DataToShell::ThreadList { .. } | DataToShell::TaskPage { .. } => self.list_pending,
                DataToShell::Page { .. } => self.event_pending,
                DataToShell::PageFailed { .. } => self
                    .list_pending
                    .filter(|pending| pending.request == *request)
                    .or(self.event_pending),
                _ => None,
            };
            if pending.is_none_or(|pending| pending.request != *request) {
                return;
            }
            reads.pending.remove(at);
        }
        match message {
            DataToShell::ThreadList {
                request,
                threads,
                next,
            } => self.apply_list(request, threads, next),
            DataToShell::Page {
                request,
                thread,
                events,
                next,
            } => {
                let Some(pending) = self.event_pending.take() else {
                    return;
                };
                if pending.revision != self.event_revision || self.open != Some(thread) {
                    return;
                }
                if pending.read == Read::NoteAnchor {
                    if let Some(mut note) = self
                        .window
                        .as_mut()
                        .and_then(|window| window.take_note(request))
                    {
                        note.after = events.first().map(|event| event.id);
                        self.screen_note = Some(note);
                        self.screen_owed = false;
                    }
                    return;
                }
                if self.cleared_main == Some(thread) {
                    self.cleared_main = None;
                }
                self.apply_events(pending.read, events, next);
                self.loaded = true;
                self.failed = false;
                if let Some(window) = &mut self.window
                    && window.failed.is_some_and(|failed| {
                        pending.read == failed || pending.read.reads_tail() && failed.reads_tail()
                    })
                {
                    window.failed = None;
                }
                if pending.proves.is_some() && !self.has_newer_events() {
                    self.proven = pending.proves;
                }
            }
            DataToShell::PageFailed { request } => self.read_failed(request),
            DataToShell::TaskPage { request, result } => self.apply_tasks(request, result),
            DataToShell::IssueCard(_)
            | DataToShell::IssueCardRead { .. }
            | DataToShell::IssueCardsDone { .. }
            | DataToShell::IssueReview { .. }
            | DataToShell::AssistantText { .. }
            | DataToShell::Work { .. }
            | DataToShell::ReplySpeech { .. }
            | DataToShell::ReplySegment { .. }
            | DataToShell::ReplyUnsegmented { .. }
            | DataToShell::ReplyWritten { .. }
            | DataToShell::ReplyMood { .. }
            | DataToShell::StepCommit { .. }
            | DataToShell::RunEnd { .. }
            | DataToShell::SceneSnapshot { .. }
            | DataToShell::ScenesRemoved { .. }
            | DataToShell::ScenesReplaced { .. }
            | DataToShell::SceneBegin { .. }
            | DataToShell::SceneStepCommit { .. }
            | DataToShell::SceneSnapshotV1 { .. }
            | DataToShell::ScenePreview { .. }
            | DataToShell::SceneCutApplied { .. }
            | DataToShell::SceneEnd { .. }
            | DataToShell::Models { .. }
            | DataToShell::HoldWords { .. }
            | DataToShell::HoldStored { .. }
            | DataToShell::EventsChanged { .. }
            | DataToShell::Transcript(_)
            | DataToShell::SegmentQueued { .. }
            | DataToShell::SpeechPcm(_) => {
                // shortcut: Presence consumes v1 frames through Presenter first; B3 removes placeholder routing.
            }
        }
        self.sync_cards();
    }

    fn apply_events(&mut self, read: Read, events: Vec<PageEvent>, next: Option<EventId>) {
        let newest = self.events.first().map(|event| event.id);
        let fresh = events.partition_point(|event| newest.is_none_or(|id| event.id > id));
        let gap = next.is_some() && fresh == events.len();
        let away = newest.is_some()
            && self.window.as_ref().is_some_and(|window| {
                window.after.is_some()
                    || match window.reading {
                        WindowReading::Following => false,
                        WindowReading::EdgeOnly => true,
                        WindowReading::Anchored(anchor) => {
                            gap || {
                                let fit = history_fit(events[..fresh].iter().chain(&self.events));
                                fit < fresh + self.events.len()
                                    && !self
                                        .events
                                        .iter()
                                        .take(fit.saturating_sub(fresh))
                                        .any(|event| event.id == anchor)
                            }
                        }
                    }
            });
        let refresh = if read == Read::Refresh {
            next.zip(newest)
                .map(|(cursor, newest)| cursor.min(EventId(newest.0.saturating_add(1))))
        } else if matches!(read, Read::WindowRefresh(_)) {
            next
        } else {
            None
        };
        match read {
            Read::First => self.replace_events(events, next),
            Read::Refresh if self.window.is_none() => self.replace_events(events, next),
            Read::More if self.window.is_none() && !self.loaded => {
                self.replace_events(events, next);
            }
            Read::Repair | Read::Refresh if !away && (!self.loaded || gap) => {
                self.replace_events(events, next);
            }
            Read::Repair | Read::Refresh => {
                if read == Read::Refresh {
                    self.drop_removed(None, &events, next);
                }
                let mut fresh = Vec::new();
                for event in events {
                    if newest.is_none_or(|id| event.id > id) {
                        if away {
                            if let Some(window) = &mut self.window {
                                window.after = newest;
                            }
                        } else {
                            fresh.push(event);
                        }
                    } else if let Some(shown) =
                        self.events.iter_mut().find(|shown| shown.id == event.id)
                    {
                        shown.kind = event.kind;
                    }
                }
                self.events.splice(0..0, fresh);
                self.trim_events(HistoryEdge::Newer);
            }
            Read::WindowRefresh(before) => {
                self.drop_removed(Some(before), &events, next);
                for event in events {
                    if let Some(shown) = self.events.iter_mut().find(|shown| shown.id == event.id) {
                        shown.kind = event.kind;
                    }
                }
            }
            Read::More => {
                for event in events {
                    if !self.events.iter().any(|old| old.id == event.id) {
                        self.events.push(event);
                    }
                }
                self.before = next;
                self.trim_events(HistoryEdge::Older);
            }
            Read::Newer => {
                self.events.splice(0..0, events);
                if let Some(window) = &mut self.window {
                    window.after = next;
                }
                self.trim_events(HistoryEdge::Newer);
            }
            Read::NoteAnchor | Read::Renamed(_) => unreachable!("not an event window read"),
        }
        if matches!(read, Read::Refresh | Read::WindowRefresh(_))
            && let Some(window) = &mut self.window
        {
            window.refresh = refresh
                .filter(|before| self.events.last().is_some_and(|oldest| *before > oldest.id));
        }
    }

    /// Drops the rows the store no longer has: a page read `before` a row holds every one from there
    /// down to `next`.
    fn drop_removed(&mut self, before: Option<EventId>, page: &[PageEvent], next: Option<EventId>) {
        self.events.retain(|shown| {
            before.is_some_and(|before| shown.id >= before)
                || next.is_some_and(|next| shown.id < next)
                || page.iter().any(|event| event.id == shown.id)
        });
    }

    fn replace_events(&mut self, events: Vec<PageEvent>, next: Option<EventId>) {
        self.events = events;
        self.before = next;
        if let Some(window) = &mut self.window {
            window.after = None;
            window.failed = None;
        }
        self.trim_events(HistoryEdge::Newer);
    }

    fn trim_events(&mut self, toward: HistoryEdge) {
        let Some(window) = &mut self.window else {
            return;
        };
        let older = toward == HistoryEdge::Older;
        let len = self.events.len();
        let retained = if older {
            history_fit(self.events.iter().rev())
        } else {
            history_fit(self.events.iter())
        };
        if retained < len {
            if older {
                self.events.drain(..len - retained);
                window.after = self.events.first().map(|event| event.id);
            } else {
                self.events.truncate(retained);
                self.before = self.events.last().map(|event| event.id);
            }
        }
    }

    /// Takes the list read `request` answers: one more read if it went stale while in flight,
    /// and none to apply if the list changed meanwhile.
    fn list_reply(&mut self, request: u32) -> Option<Pending> {
        let pending = self
            .list_pending
            .filter(|pending| pending.request == request)?;
        self.list_pending = None;
        if pending.stale && self.list_needed.is_none() {
            self.list_needed = Some(Read::Repair);
        }
        (pending.revision == self.list_revision).then_some(pending)
    }

    fn apply_list(&mut self, request: u32, threads: Vec<ThreadRow>, next: Option<ThreadCursor>) {
        let Some(pending) = self.list_reply(request) else {
            return;
        };
        if pending.read == Read::First {
            self.pages.clear();
        }
        self.took(request, &pending, &threads);
        match pending.read {
            Read::First | Read::Refresh => {
                self.rows = threads;
                self.next = next;
            }
            Read::More => {
                for row in threads {
                    if !self.rows.iter().any(|old| old.id == row.id) {
                        self.rows.push(row);
                    }
                }
                self.next = next;
            }
            Read::Repair => {
                if !self.listed {
                    self.next = next;
                }
                // shortcut: over 50 changed threads can remain out of order until reopen;
                // revisit when more than one user turn can update many threads at once.
                self.rows
                    .retain(|old| !threads.iter().any(|row| row.id == old.id));
                self.rows.splice(0..0, threads);
            }
            Read::Newer | Read::NoteAnchor | Read::WindowRefresh(_) => {
                unreachable!("a history read cannot return tasks")
            }
            Read::Renamed(_) => {
                for row in threads {
                    if let Some(old) = self.rows.iter_mut().find(|old| old.id == row.id) {
                        *old = row;
                    }
                }
            }
        }
        self.listed = true;
        self.failed = false;
    }

    /// Frees the failed request's slot, and shows the failure only when the request was still
    /// current. No retry here: the next refresh, selection or `RunState` reads again.
    fn read_failed(&mut self, request: u32) {
        let current = if let Some(pending) = self
            .list_pending
            .filter(|pending| pending.request == request)
        {
            self.list_pending = None;
            let current = pending.revision == self.list_revision;
            if current {
                self.task_read_failed(request, pending.read);
            }
            current
        } else if let Some(pending) = self
            .event_pending
            .filter(|pending| pending.request == request)
        {
            self.event_pending = None;
            let current = pending.revision == self.event_revision;
            if pending.read == Read::NoteAnchor {
                if current && let Some(window) = &mut self.window {
                    drop(window.take_note(request));
                }
                return;
            }
            if current {
                self.event_revision = self.event_revision.wrapping_add(1);
                if let Some(window) = &mut self.window {
                    window.failed = Some(pending.read);
                }
            }
            current
        } else {
            return;
        };
        self.failed |= current;
    }
}

pub fn row_label(row: &ThreadRow, settings: Option<&SettingsView>) -> String {
    if row.kind == ThreadKind::Main {
        settings
            .map_or(constants::DEFAULT_ASSISTANT_NAME, |settings| {
                settings.assistant_name.as_str()
            })
            .to_owned()
    } else {
        row.title.clone()
    }
}
