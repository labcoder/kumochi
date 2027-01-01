//! One conversation across panel lives. Only the mounted host owns list measurements.

use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use kumochi_protocol::{
    constants::{CHAT_VIDEO, DEFAULT_ASSISTANT_NAME, DIAGRAM_PICTURES},
    message::{DraftId, EventId, PageEventKind, ScreenRecipient, ThreadId},
};
use kumochi_shell_core::picker::changed_line;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::chat::{
    Answer, AnswerHandoff, Card, Day, Mapping, Notice, Reading, Row, RowKey, Tail, fell_back_line,
};
use nsh_core::color::{black, transparent_black};
use nsh_core::element::{
    AccessibilityRole, Accessible, ComponentBuilder, Element, ElementRef, Interactive, IntoElement,
    ListLayout, Memo, Owner, ParentElement, ReaderScrollEvent, Scrollable, SharedString, Signal,
    Stored, Styled, Viewability, ViewableItems, computed, dynamic, effect, element_ref, font_scale,
    list, pixel_ratio, provide_context, px, relative, request_animation_frame, signal, spawn,
    stored, timer, untracked, view, when,
};
use nsh_core::geometry::{Bounds, Points, Size, deg, percentage};
use nsh_core::{
    EdgeInsets, KeyCapture, KeyEvent,
    keymap::{Key, Keystroke, Modifiers},
};
use time::{Date, UtcDateTime};

use super::shell::chat::{
    Chat, Input, PreviewShown, StoppedRow, Visit,
    issues::{IssueQuestion, IssueRow},
};
use super::typing_view::{self, Room};
use crate::platform::surface_view::HostKind;
use crate::ui::button::{Kind, compact, compact_height, floating};
use crate::ui::control::focus_ring;
use crate::ui::focus::keep_focus;
use crate::ui::question::question;
use crate::ui::text::{body, muted};
use crate::words::catalog;

#[path = "chat_view/answer.rs"]
mod answer;
#[path = "chat_view/card.rs"]
mod card;
#[path = "chat_view/clip.rs"]
mod clip;
pub(crate) use answer::{LINK_SCHEMES, Note, Notes, copy, plain};
use pictures::Pictures;
pub(crate) use row::COPIED_FOR;
pub(crate) use row::under_newest;
#[path = "chat_view/lightbox.rs"]
mod lightbox;
#[path = "chat_view/pictures.rs"]
mod pictures;
#[path = "chat_view/reading.rs"]
mod reading;
#[path = "chat_view/row.rs"]
mod row;
#[path = "chat_view/work.rs"]
mod work;

#[cfg(test)]
#[path = "chat_view/publication_tests.rs"]
mod publication_tests;

#[cfg(all(test, windows))]
#[path = "chat_view/answer_tests.rs"]
mod answer_tests;
#[cfg(all(test, windows))]
#[path = "chat_view/tests.rs"]
pub(crate) mod tests;

const EPOCH_DAY: i32 = UtcDateTime::UNIX_EPOCH.to_julian_day();
const LIST_TOP: f32 = 20.0;
const LIST_BOTTOM: f32 = 8.0;
/// The height Latest's slot takes under the list.
pub(crate) fn latest_slot() -> Points {
    compact_height() + px(LIST_BOTTOM)
}
const LIST_SIDE: f32 = 20.0;
const QUARTER_HOUR_MS: i64 = 900_000;

pub(super) fn local_day(ms: i64) -> Day {
    day_at(ms, super::local_date)
}

fn day_at(ms: i64, local_date: impl FnOnce(UtcDateTime) -> Option<Date>) -> Day {
    UtcDateTime::from_unix_timestamp(ms.div_euclid(1_000))
        .ok()
        .and_then(local_date)
        .map_or_else(
            || Day(ms.div_euclid(86_400_000)),
            |date| Day(i64::from(date.to_julian_day() - EPOCH_DAY)),
        )
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a wall clock in milliseconds fits i64, and `as` saturates past it"
)]
pub(crate) fn now_ms() -> i64 {
    nsh_core::time::unix_ms() as i64
}

fn date_label_on(day: Day, today: Day, strings: &Strings) -> String {
    if day == today {
        strings.get(Text::ChatToday)
    } else if day.0.checked_add(1) == Some(today.0) {
        strings.get(Text::ChatYesterday)
    } else {
        i32::try_from(day.0)
            .ok()
            .and_then(|days| EPOCH_DAY.checked_add(days))
            .and_then(|julian| Date::from_julian_day(julian).ok())
            .map_or_default(|date| crate::words::date_label(strings, date))
    }
}

/// One list cell's inputs.
#[derive(Clone, PartialEq)]
struct Cell {
    key: RowKey,
    row: Row,
    gap: f32,
    older: bool,
    assistant: String,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each says one thing the view shows on its own"
)]
#[derive(PartialEq)]
struct Page {
    life: Option<(u64, ThreadId)>,
    sent: u64,
    mapping: Mapping,
    rows: Vec<(RowKey, Row)>,
    alias: Option<AnswerHandoff>,
    list_keys: HashMap<RowKey, RowKey>,
    tail: Tail,
    read_failed: bool,
    older: bool,
    newer: bool,
    assistant: String,
    writing: bool,
    slow: bool,
    card: Option<Card>,
}

impl Page {
    /// What the list knows each row by. Older messages of a day part its line from the reader, so
    /// that line goes by the row under it too: the list must not hold them by it.
    fn keys(&self) -> Vec<(RowKey, Option<RowKey>)> {
        let listed = |key| *self.list_keys.get(key).unwrap_or(key);
        let rows = self.rows.iter().enumerate();
        rows.map(|(at, (key, _))| {
            let under = matches!(key, RowKey::Day(_)).then(|| self.rows.get(at + 1));
            (listed(key), under.flatten().map(|(key, _)| listed(key)))
        })
        .collect()
    }

    fn stored_key(&self, key: RowKey) -> RowKey {
        self.alias.as_ref().map_or(key, |alias| alias.stored(key))
    }

    /// Whether the top of `key`'s stored activity row has changed since `old`, as when an older page
    /// brings the start of its run. Its newest event, which keys it, stays.
    fn joined(&self, old: &Self, key: RowKey) -> bool {
        let first = |page: &Self| {
            page.rows.iter().find_map(|&(k, row)| match row {
                Row::Work(work) if k == key => work.events.map(|(first, _)| first),
                _ => None,
            })
        };
        matches!((first(old), first(self)), (Some(was), Some(now)) if was != now)
    }

    /// The space at the top of row `at`, under the row before it.
    fn gap(&self, at: usize) -> f32 {
        match (at.checked_sub(1).map(|i| self.rows[i].1), self.rows[at].1) {
            (None, _) => 0.0,
            (Some(Row::Mine(_)), Row::Kumo(_)) | (Some(Row::Kumo(_)), Row::Mine(_)) => 20.0,
            _ => 8.0,
        }
    }
}

/// What a change to the conversation already waits for, and the visits it had.
#[derive(Default)]
struct Pace {
    /// The life whose growing answer is read out next.
    speaking: Option<(u64, ThreadId)>,
    /// A publish on the next frame.
    scheduled: bool,
    /// Visits to the conversation so far, which number the next.
    visits: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Conversation {
    chat: Stored<Chat>,
    page: Signal<Page>,
    life: Memo<Option<(u64, ThreadId)>>,
    /// The chat version of the last page built; issue rows read again only when it moves.
    version: Signal<u64>,
    reading: Signal<Reading>,
    passage: Stored<Option<Passage>>,
    known_end: Stored<Option<RowPlace>>,
    live: Signal<u64>,
    spoken: Signal<u64>,
    pace: Stored<Pace>,
    /// Activity rows the reader opened or closed, by key, until the reading life ends.
    opened: Stored<HashMap<RowKey, bool>>,
    strings: Stored<Rc<Strings>>,
    today: Signal<Day>,
    pictures: Pictures,
    /// None while videos are off: no message is read for a path.
    clips: Stored<Option<clip::Preview>>,
}

impl Conversation {
    /// The reader left the end of a conversation read to its newest message.
    #[cfg(test)]
    pub(crate) fn fixture_reads_older(self) {
        let mut page = self.chat.with(|chat| Self::page(chat, None));
        page.tail = Tail::Newest;
        self.page.set(page);
        self.reading.set(Reading::Paused);
    }

    fn shows_latest(self) -> bool {
        self.page.with(|p| match p.tail {
            Tail::Evicted => true,
            Tail::Newest => self.reading.get() != Reading::Following,
            Tail::Unknown => false,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture_covered(self) {
        self.pictures.cover();
    }

    /// Whether an expanded picture covers the host the conversation shows in.
    pub(crate) fn covered(self) -> bool {
        self.pictures.covered()
    }

    pub(crate) fn new(chat: Chat) -> Self {
        let draw = DIAGRAM_PICTURES.then(pictures::in_worker).flatten();
        let preview = CHAT_VIDEO.then(clip::on_this_device);
        Self::with_media(chat, Pictures::new(draw), preview)
    }

    fn with_media(chat: Chat, pictures: Pictures, preview: Option<clip::Preview>) -> Self {
        let page = signal(Self::page(&chat, None));
        pictures.follow(chat.stretch());
        let today = signal(chat.day(now_ms()));
        Self {
            page,
            life: computed(move || page.with(|p| p.life)),
            version: signal(chat.version()),
            chat: stored(chat),
            reading: signal(Reading::Following),
            passage: stored(None),
            known_end: stored(None),
            live: signal(0),
            spoken: signal(0),
            pace: stored(Pace::default()),
            opened: stored(HashMap::new()),
            strings: stored(catalog()),
            today,
            pictures,
            clips: stored(preview),
        }
    }

    /// The previews `key`'s answer shows, by URL: read again when the chat's version moves.
    pub(crate) fn previews(self, key: RowKey) -> Vec<(String, PreviewShown)> {
        self.version.get();
        self.chat.with(|chat| chat.previews(key))
    }

    /// The thread the conversation reads now, if any.
    pub(crate) fn thread(self) -> Option<ThreadId> {
        self.life.get().map(|(_, thread)| thread)
    }

    pub(crate) fn ready_for_report(self) -> bool {
        self.page
            .with(|p| !p.read_failed && p.card.is_none() && p.tail != Tail::Unknown)
    }

    fn page(chat: &Chat, previous: Option<&Page>) -> Page {
        let (mapping, rows, tail, read_failed, older, newer, assistant) =
            chat.read(|threads, rows, _| {
                let tail = threads.chat_tail();
                let reading = threads.reading();
                let read_failed = !reading
                    && rows
                        .rows()
                        .iter()
                        .any(|(k, _)| matches!(k, RowKey::Notice(Notice::ReadFailed(_), _)));
                let ready = !reading && !read_failed;
                (
                    rows.mapping(),
                    rows.rows().to_vec(),
                    tail,
                    read_failed,
                    ready && tail != Tail::Unknown && threads.before.is_some(),
                    ready && tail == Tail::Evicted,
                    threads
                        .settings
                        .as_ref()
                        .map_or(DEFAULT_ASSISTANT_NAME, |s| s.assistant_name.as_str())
                        .to_owned(),
                )
            });
        let life = chat.reading_life();
        let alias = chat.handoff();
        let mut list_keys = HashMap::new();
        if let Some(handoff) = &alias {
            list_keys.extend(handoff.keys.iter().map(|&(live, stored)| (stored, live)));
        }
        if let Some(old) = previous.filter(|old| old.life == life && !old.list_keys.is_empty()) {
            for &(key, _) in &rows {
                if let Some(&live) = old.list_keys.get(&key) {
                    list_keys.insert(key, live);
                }
            }
        }
        Page {
            life,
            sent: chat.sent(),
            mapping,
            rows,
            tail,
            read_failed,
            older,
            newer,
            assistant,
            alias,
            list_keys,
            writing: chat.writing(),
            slow: chat.slow(),
            card: chat.card(),
        }
    }

    pub(crate) fn erase_status(self, status: kumochi_shell_core::runs::EraseStatus) {
        self.pictures.erase_status(status);
    }

    pub(crate) fn changed(self) {
        let stretch = self.chat.with(|chat| chat.stretch());
        let left = self.pictures.follow(stretch);
        let (life, writing, sent) = self
            .chat
            .with(|chat| (chat.reading_life(), chat.writing(), chat.sent()));
        // What was left goes before any frame, which a hidden host doesn't draw.
        if left
            || life.is_none()
            || self.page.with_untracked(|page| {
                page.life != life || page.sent != sent || (page.writing && !writing)
            })
        {
            self.publish();
            return;
        }
        if writing && self.pace.with(|pace| pace.speaking) != life {
            self.pace.with(|pace| pace.speaking = life);
            spawn(async move {
                timer(Duration::from_millis(500)).await;
                self.pace.with(|pace| {
                    if pace.speaking == life {
                        pace.speaking = None;
                    }
                });
                if self.chat.with(|chat| chat.reading_life()) == life {
                    self.spoken.update(|n| *n = n.wrapping_add(1));
                }
            });
        }
        if !self
            .pace
            .with(|pace| std::mem::replace(&mut pace.scheduled, true))
        {
            request_animation_frame(move |_| {
                self.pace.with(|pace| pace.scheduled = false);
                self.publish();
            });
        }
    }

    fn publish(self) {
        let page = self.chat.with(|chat| {
            let version = chat.version();
            (self.version.get_untracked() != version).then(|| {
                (
                    version,
                    self.page.with_untracked(|old| Self::page(chat, Some(old))),
                )
            })
        });
        if let Some((version, page)) = page {
            let retired = self.page.with_untracked(|old| old.life != page.life);
            if retired || self.page.with_untracked(|old| old.sent != page.sent) {
                self.known_end.replace(None);
                self.reading.set(Reading::Following);
                self.passage.replace(None);
            }
            if retired {
                self.opened.with(HashMap::clear);
            } else {
                if let Some(alias) = page.alias.as_ref().filter(|alias| {
                    self.page
                        .with_untracked(|old| old.alias.as_ref() != Some(*alias))
                }) {
                    self.opened.with(|opened| {
                        for &(live, stored) in alias.keys.iter() {
                            if let Some(open) = opened.remove(&live) {
                                opened.insert(stored, open);
                            }
                        }
                    });
                }
                // A row's place counts from its gap, which an older row above it can change.
                let gap = |page: &Page, key| {
                    let at = page.rows.iter().position(|(k, _)| *k == key);
                    at.map_or(0.0, |at| page.gap(at))
                };
                let widened = |key| {
                    gap(&page, page.stored_key(key)) - self.page.with_untracked(|old| gap(old, key))
                };
                if let Some(mut place) = self.known_end.get() {
                    place.joined |= self.page.with_untracked(|old| page.joined(old, place.key));
                    if !place.joined {
                        place.inset += px(widened(place.key));
                    }
                    place.key = page.stored_key(place.key);
                    self.known_end.replace(
                        page.rows
                            .iter()
                            .any(|(key, _)| *key == place.key)
                            .then_some(place),
                    );
                }
                if let Reading::At(mut anchor) = self.reading.get_untracked() {
                    let key = RowKey::Event(anchor.event);
                    anchor.offset = (anchor.offset + widened(key)).max(0.0);
                    if page.rows.iter().any(|(k, _)| *k == key) {
                        self.reading.set(Reading::At(anchor));
                    } else {
                        self.reading.set(Reading::Paused);
                        self.passage.replace(None);
                    }
                }
            }
            self.page.set(page);
            self.version.set(version);
        }
        self.live.update(|n| *n = n.wrapping_add(1));
    }

    fn follow_today(self) {
        let refresh = move || {
            let now = now_ms();
            self.today.set(self.chat.with(|chat| chat.day(now)));
            now
        };
        let mut now = refresh();
        spawn(async move {
            loop {
                // Every zone's midnight falls on a quarter hour, so each date change is seen on time.
                // shortcut: timers don't count sleep, so after resume or a clock or zone change a label
                // can lag up to a quarter hour; also refresh on resume once nsh reports it.
                let left = QUARTER_HOUR_MS - now.rem_euclid(QUARTER_HOUR_MS);
                timer(Duration::from_millis(left.unsigned_abs())).await;
                now = refresh();
            }
        });
    }

    /// The File issue question `visit` shows, read again only when the chat's version moves.
    fn issue_question(self, visit: &Visit) -> Option<IssueQuestion> {
        self.version.get();
        self.chat
            .with(|chat| self.strings.with(|s| chat.issue_question(visit, s)))
    }

    /// Kumo's note that a task stopped, read again only when the chat's version moves.
    fn stopped(self, event: EventId) -> StoppedRow {
        self.version.get();
        self.chat
            .with(|chat| self.strings.with(|s| chat.stopped_row(event, s)))
    }

    /// The line `event`'s repeat shows and the model it names, read again only when the chat's
    /// version moves.
    fn repeat_line(self, event: EventId) -> Option<(String, ScreenRecipient)> {
        self.version.get();
        self.chat
            .with(|chat| self.strings.with(|s| chat.repeat_line(event, s)))
    }

    /// A saved issue's row, read again only when the chat's version moves.
    fn issue(self, event: EventId, draft: DraftId) -> IssueRow {
        self.version.get();
        self.chat
            .with(|chat| self.strings.with(|s| chat.issue_row(event, draft, s)))
    }

    fn body(self, key: RowKey) -> (SharedString, bool) {
        if self.life.get().is_none() {
            return Default::default();
        }
        if matches!(key, RowKey::Answer(_) | RowKey::AnswerAfter(..)) {
            self.live.get();
        }
        if matches!(
            key,
            RowKey::Notice(Notice::ModelChanged | Notice::Screen, Some(_))
        ) {
            self.version.get();
        }
        self.chat.with(|chat| {
            chat.read(|threads, _, shown| match key {
                RowKey::Day(day) => (
                    self.strings
                        .with(|s| date_label_on(day, self.today.get(), s))
                        .into(),
                    false,
                ),
                RowKey::Answer(run) | RowKey::AnswerAfter(run, _) => {
                    shown.filter(|s| s.run == run).map_or_default(|s| {
                        let (text, cut) = s.part(row::part(key));
                        (Arc::<str>::from(text).into(), cut)
                    })
                }
                RowKey::Notice(Notice::Screen, _) => (
                    threads
                        .visible_screen_note()
                        .map_or_else(String::new, |n| {
                            self.strings
                                .with(|s| s.with_model(n.text, n.model.as_str()))
                        })
                        .into(),
                    false,
                ),
                RowKey::Notice(Notice::ModelChanged, Some(id)) => threads
                    .events
                    .iter()
                    .find(|e| e.id == id)
                    .map_or_default(|e| match &e.kind {
                        PageEventKind::ModelChanged { choice } => (
                            chat.models(|models| {
                                self.strings.with(|s| {
                                    changed_line(
                                        s,
                                        models.iter().map(|(c, m)| (*c, m)),
                                        choice.as_ref(),
                                    )
                                })
                            })
                            .into(),
                            false,
                        ),
                        _ => Default::default(),
                    }),
                RowKey::Notice(Notice::FellBack, Some(id)) => threads
                    .events
                    .iter()
                    .find(|e| e.id == id)
                    .and_then(|e| self.strings.with(|s| fell_back_line(s, &e.kind)))
                    .map_or_default(|line| (line.into(), false)),
                RowKey::Event(id) | RowKey::Notice(_, Some(id)) => threads
                    .events
                    .iter()
                    .find(|e| e.id == id)
                    .map_or_default(|e| (Arc::<str>::from(e.text.as_str()).into(), e.cut)),
                _ => Default::default(),
            })
        })
    }
}

#[derive(Clone, Copy)]
struct Passage {
    event: EventId,
    width: Points,
    /// The text size, against the usual one, the message was laid out at.
    text: f32,
    fraction: f32,
    /// A new width places it by its fraction: one taller than the list, or whose place has moved
    /// by it already. Any other keeps its depth.
    by_fraction: bool,
}

#[derive(Clone, Copy)]
struct RowPlace {
    key: RowKey,
    inset: Points,
    size: Size<Points>,
    /// The text size `size` was laid out at.
    text: f32,
    /// The row's top has changed since, so only what is under the row is still in place.
    joined: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct RowLayout {
    visit: u64,
    mapping: Mapping,
    viewport: Size<Points>,
    text: f32,
}

/// Whether `a` and `b` are one column's width. A row's frame is on whole device pixels, and the
/// list's width less its sides isn't: at 125% a 642-pixel list makes them 473.59998 and
/// 473.60001, and at 114 DPI a 684-pixel list makes them 636.5 pixels and 637. Rounding moves a
/// row's width by at most half a pixel and half the 64th of one the core snaps to first, so 0.51
/// takes every row for its column. At such a tie the next whole pixel width counts as the same.
fn same_width(a: Points, b: Points) -> bool {
    ((a.0 - b.0) * untracked(pixel_ratio)).abs() < 0.51
}

impl RowPlace {
    fn in_column(self, width: Points, text: f32) -> Points {
        // Estimate reflow from the old column, never from the length of a later answer. Text
        // twice the size takes twice the lines, each twice as tall.
        let grown = (text / self.text).powi(2) * self.size.width.0 / width.0;
        let same = same_width(width, self.size.width) && text.to_bits() == self.text.to_bits();
        if !same && self.inset.0 > 0.0 {
            px(self.inset.0.min(self.size.height.0) * grown)
        } else {
            self.inset
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Viewport {
    Measured,
    FollowingEnd(Size<Points>),
    CheckingEnd(u64),
    NeedsMeasurement,
    /// A reader's sample reached rows no cell showed: the next row layout measures the place.
    Unseen,
    OffsetNotInstalled,
}

/// The list's end.
#[derive(Clone, Copy)]
struct Bottom {
    /// How tall the slow turn's line stands under the last row, or the room it left.
    line: Signal<Points>,
    /// The empty space under both, and its height.
    end: ElementRef,
    blank: Memo<Points>,
    /// How much of Latest's slot lies over the list.
    over: Memo<Points>,
    /// Latest shows there, and rows end above it.
    cleared: Memo<bool>,
}

impl Bottom {
    fn new(conversation: Conversation, room: Room) -> Self {
        let over = computed(move || {
            if room.shares_footer() {
                under_newest()
            } else {
                px(0.0)
            }
        });
        let line = signal(px(0.0));
        // A settled message brings Copy's height under it, and nothing else has any.
        let copied = move || {
            line.get() == px(0.0)
                && conversation.page.with(|p| match p.rows.last() {
                    Some(&(_, Row::Kumo(answer))) => answer != Answer::Writing,
                    row => matches!(row, Some((_, Row::Mine(_)))),
                })
        };
        Self {
            line,
            end: element_ref(),
            blank: computed(move || {
                if copied() {
                    px(LIST_BOTTOM)
                } else {
                    over.get().max(px(LIST_BOTTOM))
                }
            }),
            over,
            cleared: computed(move || room.clears_latest() && conversation.shows_latest()),
        }
    }
}

#[derive(Clone, Copy)]
struct List {
    conversation: Conversation,
    /// The message box, which takes the focus from a repeat its press turns to Sending….
    field: ElementRef,
    element: ElementRef,
    bottom: Stored<Bottom>,
    width: Signal<Points>,
    height: Signal<Points>,
    active: Memo<bool>,
    visit: Memo<Option<u64>>,
    viewport: Stored<Option<(u64, Viewport)>>,
    delta_basis: Stored<Option<(RowLayout, RowPlace)>>,
    jump: Signal<u64>,
    cursor: Signal<Option<RowKey>>,
    active_message: Signal<Option<(RowKey, ElementRef)>>,
    sizes: Stored<HashMap<RowKey, Size<Points>>>,
    /// Counts what moves the reader, and the presses, page keys and wheel notches, with the card
    /// whose button was pressed since the last of those.
    serial: Stored<(u64, u64, Option<reading::Press>)>,
    send: Stored<Rc<dyn Fn(Input)>>,
    /// Opens Settings › Connections, where a failure's cause is mended.
    connections: Stored<Rc<dyn Fn()>>,
    moves: Stored<Moves>,
}

/// Which of a failure's moves can be made now.
#[derive(Clone, Copy)]
pub(crate) struct Moves {
    pub(crate) manage_usage: Memo<bool>,
    /// The box's chip takes a press, so its picker can open.
    pub(crate) pick_model: Memo<bool>,
}

impl List {
    fn accepts(self, visit: Option<u64>) -> bool {
        visit.is_some() && self.active.get_untracked() && self.visit.get_untracked() == visit
    }

    /// Puts the focus on `opener` as what it opened over the chat in the visit `during` closes, or in
    /// the message box where the whole of it isn't in view: the system scrolls the chat to what takes
    /// the focus, and the chat is to stay where it is.
    fn hand_back(self, opener: Option<ElementRef>, during: u64) {
        let (button, list) = (
            opener.map(|opener| opener.measure()),
            self.element.measure(),
        );
        // The list can take the opener's row away meanwhile, and what the row owns with it.
        Owner::detached().run(|| {
            drop(spawn(async move {
                let button = match button {
                    Some(button) => button.await,
                    None => None,
                };
                let list = list.await;
                if untracked(|| self.visit.try_get()) != Some(Some(during)) {
                    return;
                }
                let shows = button.zip(list).is_some_and(|(button, list)| {
                    let (top, bottom) = (list.page.y, list.page.y + list.frame.size.height);
                    button.page.y >= top && button.page.y + button.frame.size.height <= bottom
                });
                opener.filter(|_| shows).unwrap_or(self.field).focus();
            }));
        });
    }

    /// Whether the list acts on the keys and the wheel in `visit`: not while a picture is over it.
    fn hears(self, visit: Option<u64>) -> bool {
        self.accepts(visit)
            && self
                .conversation
                .chat
                .with(|chat| chat.expanded().is_none())
    }

    fn send(self, input: Input) {
        if self.active.get_untracked() {
            (self.send.get())(input);
        }
    }

    fn connections(self) {
        (self.connections.get())();
    }

    /// Pick another model, on the card or a failed message: opens the box's own picker, and can't
    /// be pressed while the box's chip can't. Disabled with the focus on it, it hands the focus to
    /// the message box.
    fn pick_model(self, visit: Option<u64>) -> nsh_base::ButtonElement {
        let label = self
            .conversation
            .strings
            .with(|strings| strings.get(Text::ChatPickAnotherModel));
        let moves = self.moves.get();
        let blocked = move || !self.active.get() || !moves.pick_model.get();
        let part = element_ref();
        // A list going inactive isn't the link's own doing, so it hands on nothing.
        let waits = move || self.active.get() && !moves.pick_model.get();
        keep_focus(
            part,
            move || !waits(),
            move || {
                if self.accepts(visit) {
                    self.field.focus();
                }
            },
        );
        compact(label, Kind::Link, blocked)
            .element_ref(&part)
            .on_press(move || {
                if self.accepts(visit) {
                    self.send(Input::PickModel);
                    self.field.focus();
                }
            })
    }

    fn observe_layout(self, mapping: Memo<Mapping>) {
        let conversation = self.conversation;
        let more = computed(move || conversation.page.with(|p| p.older || p.newer));
        let last_text = stored(untracked(font_scale));
        effect(move || {
            let text = font_scale();
            if last_text.replace(text).to_bits() != text.to_bits() {
                self.sizes.with(HashMap::clear);
            }
            let active = self.active.get();
            let visit = self.visit.get();
            let width = self.width.get();
            let height = self.height.get();
            let mapping = mapping.get();
            more.get();
            let layout = visit.map(|visit| RowLayout {
                visit,
                mapping,
                viewport: Size::new(width, height),
                text,
            });
            self.delta_basis.with(|basis| {
                if basis.is_some_and(|(source, _)| Some(source) != layout) {
                    *basis = None;
                }
            });
            self.sizes.with(|sizes| {
                conversation.page.with_untracked(|p| {
                    sizes.retain(|key, _| p.rows.iter().any(|(k, _)| k == key));
                });
            });
            let stamp = self.invalidate();
            if active && width.0 > 0.0 {
                // The row still has its old size here: its new one comes with the next layout.
                if let Some(place) = conversation.known_end.get().filter(|p| p.joined) {
                    let own = RowPlace {
                        joined: false,
                        ..place
                    };
                    conversation
                        .known_end
                        .replace(self.row_under(place).or(Some(own)));
                }
                // With the new rows, not a frame later: the row the list holds by itself can be another.
                let held =
                    self.viewport.get() == visit.map(|v| (v, Viewport::Measured)) && self.hold();
                request_animation_frame(move |_| {
                    if self.accepts(visit)
                        && self.width.get_untracked() == width
                        && self.height.get_untracked() == height
                        && conversation.page.with_untracked(|p| p.mapping) == mapping
                        && self.serial.get().0 == stamp
                        // Rows about to change would renumber the row a scroll here names.
                        && self.current_mapping() == Some(mapping)
                    {
                        let reading = conversation.reading.get_untracked();
                        match self
                            .viewport
                            .get()
                            .filter(|(v, _)| Some(*v) == visit)
                            .map(|(_, state)| state)
                        {
                            Some(Viewport::OffsetNotInstalled | Viewport::CheckingEnd(_)) => {}
                            Some(Viewport::NeedsMeasurement | Viewport::Unseen) => {
                                self.remeasure();
                            }
                            Some(Viewport::Measured | Viewport::FollowingEnd(_))
                                if reading == Reading::Paused =>
                            {
                                self.remeasure();
                            }
                            _ => {
                                if !held {
                                    self.restore();
                                }
                                self.look();
                            }
                        }
                    }
                });
            }
        });
    }

    fn older_button(self, focusable: impl Fn() -> bool + 'static) -> impl IntoElement {
        let visit = self.visit.get();
        view().items_center().child(
            compact(
                self.conversation
                    .strings
                    .with(|s| s.get(Text::OlderMessages)),
                Kind::Link,
                move || !self.active.get(),
            )
            .on_press(move || {
                if self.accepts(visit) {
                    self.older();
                }
            })
            .focusable(focusable),
        )
    }

    /// What cell `index` is drawn from, so a publish that leaves it alone doesn't redraw it.
    fn cell_of(self, index: usize) -> Option<Cell> {
        self.conversation.page.with(|p| {
            let &(key, row) = p.rows.get(index)?;
            Some(Cell {
                key,
                row,
                gap: p.gap(index),
                older: index == 0 && p.older,
                assistant: p.assistant.clone(),
            })
        })
    }

    fn cell(self, cell: &Cell, first_visible: Signal<bool>) -> impl IntoElement + use<> {
        let visit = self.visit.get();
        let &Cell {
            key,
            row,
            gap,
            older,
            ..
        } = cell;
        let first = std::cell::Cell::new(true);
        let mut view = view()
            .pt(px(gap))
            .on_layout(move |bounds: &Bounds<Points>| {
                if self.accepts(visit) {
                    self.row_layout(key, bounds.size, &first);
                }
            });
        if older {
            view = view.child(self.older_button(move || first_visible.get()));
        }
        view.child(row::row(self, &cell.assistant, key, row))
    }

    /// What Latest hides of the list.
    fn hidden(self) -> EdgeInsets {
        let bottom = if self.bottom.get().cleared.get() {
            under_newest()
        } else {
            px(0.0)
        };
        EdgeInsets {
            bottom,
            ..EdgeInsets::default()
        }
    }

    /// Rows scrolled under the top fade out over its inset; at rest the fade covers no row. A list
    /// at its least height has no line to spare for it. Where Latest lies over the list, the rows
    /// end above it.
    fn faded(self, list: impl IntoElement) -> impl IntoElement {
        view()
            .size_full()
            .child(list)
            .mask_linear(deg(180.0), move || {
                let height = self.height.get();
                let top = if height < typing_view::reading_min() + px(LIST_TOP) {
                    px(0.0)
                } else {
                    px(LIST_TOP)
                };
                let mut stops = vec![(transparent_black(), px(0.0)).into(), (black(), top).into()];
                let end = height - self.hidden().bottom;
                if end < height {
                    stops.push((black(), end).into());
                    stops.push((transparent_black(), end).into());
                }
                stops
            })
    }

    fn reader_prefix(self) -> Memo<String> {
        computed(move || {
            format!(
                "chat:{}:{}:",
                self.visit.get().unwrap_or_default(),
                self.jump.get()
            )
        })
    }

    fn rows(self, host: HostKind, mapping: Memo<Mapping>) -> impl IntoElement {
        let c = self.conversation;
        let reader = self.reader_prefix();
        let tag = computed(move || reader.with(|id| format!("{id}{}", mapping.get().generation())));
        let follow = computed(move || c.page.with(|p| p.tail).follows(c.reading.get()));
        dynamic(move || {
            let visit = self.visit.get();
            provide_context(answer::picture::Screen {
                list: self.element,
                active: self.active,
            });
            provide_context(self);
            provide_context(host);
            let first_visible = signal(false);
            let list = list(
                move || c.page.with(|p| p.rows.len()),
                move |at| {
                    let cell = computed(move || self.cell_of(at.index()));
                    dynamic(move || cell.with(|c| c.as_ref().map(|c| self.cell(c, first_visible))))
                },
            )
            .element_ref(&self.element)
            .native_id(tag)
            .viewability(Viewability {
                item_visible_threshold: Some(percentage(1.0)),
                ..Default::default()
            })
            .on_viewable_items_change(move |items: &ViewableItems| {
                first_visible.set(items.indices().contains(&0));
            })
            .empty(when(
                move || c.page.with(|p| p.older),
                move || self.older_button(|| true),
            ))
            .keys(move || c.page.with(Page::keys))
            // `Wants` asks for pages. Listening makes the list hold its rows at its very start too.
            .on_load_more_at_start(|| {})
            .estimated_item_size(px(82.0))
            .content_padding_x(px(LIST_SIDE))
            .content_padding_top(px(LIST_TOP))
            .scrollbar_inset(move || self.hidden())
            .footer(row::footer(self))
            .follow_end(move || follow.get().then_some(px(1.0)))
            .size_full()
            .role(AccessibilityRole::List)
            .focusable(move || self.active.get())
            .accessibility_active_descendant(move || {
                let current = self.cursor.get()?;
                self.active_message
                    .get()
                    .filter(|(key, _)| *key == current)
                    .map(|(_, target)| target)
            })
            .label(move || {
                c.page.with(|p| {
                    c.strings
                        .with(|s| s.with_names(Text::ChatConversation, &p.assistant))
                })
            })
            .focus_visible(focus_ring)
            .capture_keys(KeyCapture::keys(
                [
                    Key::Up,
                    Key::Down,
                    Key::Home,
                    Key::End,
                    Key::PageUp,
                    Key::PageDown,
                ]
                .map(|key| Keystroke {
                    key,
                    modifiers: Modifiers::default(),
                }),
            ))
            .on_key_down(move |key: &KeyEvent| {
                if self.hears(visit) {
                    self.move_cursor(key);
                }
            })
            .reader_focus(true)
            .on_reader_scroll(visit, move |event: &ReaderScrollEvent| {
                if Some(event.scope) == visit
                    && reader.with_untracked(|id| event.host.starts_with(id))
                {
                    tag.with_untracked(|host| self.scrolled(event, host));
                }
            })
            .on_wheel(move |event: &nsh_core::WheelEvent| {
                if self.hears(visit) {
                    self.wheel(visit, event);
                }
            })
            .on_layout(move |bounds: &Bounds<Points>| {
                if self.visit.get_untracked() == visit {
                    self.height.set(bounds.size.height);
                    self.width.set(bounds.size.width);
                }
            });
            self.faded(list)
        })
    }
    fn observe_cursor(self) {
        let life = stored(self.conversation.life.get_untracked());
        let visit = stored(self.visit.get_untracked());
        effect(move || {
            let current = self.visit.get();
            let changed_host = visit.replace(current) != current;
            self.conversation.page.with(|p| {
                let retired = life.replace(p.life) != p.life;
                if retired {
                    self.sizes.with(HashMap::clear);
                }
                if retired || changed_host {
                    self.cursor.set(None);
                    self.active_message.set(None);
                } else if let Some(cursor) = self.cursor.get_untracked() {
                    let key = p.stored_key(cursor);
                    self.cursor
                        .set(p.rows.iter().any(|(k, _)| *k == key).then_some(key));
                }
            });
        });
    }
}

pub(crate) fn content(
    conversation: Conversation,
    field: ElementRef,
    active: impl Fn() -> bool + 'static,
    authority: Signal<Option<Visit>>,
    send: impl Fn(Visit, Input) + 'static,
    connections: impl Fn() + 'static,
    (moves, room, host): (Moves, Room, HostKind),
) -> (impl IntoElement, impl IntoElement) {
    let shares_footer = move || room.shares_footer();
    let active = computed(active);
    let life = conversation.life;
    let submission = computed(move || conversation.page.with(|p| p.sent));
    let scope = computed(move || {
        if !active.get() || life.get().is_none() {
            return None;
        }
        let visit = authority.get()?;
        submission.get();
        let id = conversation.pace.with(|pace| {
            pace.visits = pace.visits.wrapping_add(1);
            pace.visits
        });
        Some((id, visit))
    });
    let visit = computed(move || scope.with(|scope| scope.as_ref().map(|(id, _)| *id)));
    let mapping = computed(move || conversation.page.with(|p| p.mapping));
    let question = computed(move || {
        let visit = scope.with(|scope| scope.as_ref().map(|(_, visit)| visit.clone()))?;
        conversation.issue_question(&visit)
    });
    let list = List {
        conversation,
        field,
        element: element_ref(),
        bottom: stored(Bottom::new(conversation, room)),
        width: signal(px(0.0)),
        height: signal(px(0.0)),
        active,
        visit,
        viewport: stored(None),
        delta_basis: stored(None),
        jump: signal(0),
        cursor: signal(None),
        active_message: signal(None),
        sizes: stored(HashMap::new()),
        serial: stored((0, 0, None)),
        send: stored(Rc::new(move |input| {
            if let Some((_, visit)) = scope.get_untracked() {
                send(visit, input);
            }
        })),
        connections: stored(Rc::new(connections)),
        moves: stored(moves),
    };
    conversation.follow_today();
    list.observe_cursor();
    list.observe_layout(mapping);
    let recovery = computed(move || {
        active
            .get()
            .then(|| conversation.page.with(|p| p.card))
            .flatten()
    });
    room.follow_card(move || recovery.with(Option::is_some));
    let history = view()
        .flex_grow(1.0)
        .flex_shrink_0()
        .flex_col()
        .child(
            view()
                .flex_1()
                .min_h(move || room.list_min())
                .child(list.rows(host, mapping)),
        )
        .child(when(
            move || recovery.with(Option::is_none) || shares_footer(),
            move || latest(list, LIST_BOTTOM, move || list.bottom.get().over.get()),
        ))
        .child(dynamic(move || {
            question.get().map(|shown| issue_question(list, shown))
        }))
        .child(lightbox::lightbox(list));
    let footer = dynamic(move || {
        recovery.get().map(|shown| {
            view()
                .flex_col()
                .flex_shrink_0()
                .child(when(
                    move || !shares_footer(),
                    move || latest(list, 0.0, || px(0.0)),
                ))
                .child(room.card(card::card(list, shown, room)))
        })
    });
    (history, footer)
}

/// Latest's slot below the list keeps its height while Latest comes and goes: a slot that came
/// with it resized the list each time arriving at the end hid it, moving the extent under the
/// reader's thumb, and an overlay would cover the last line (OSC-1735). The space `under` it holds
/// its ring, which the page would cut or scroll for. A page with no
/// height to spare for a slot has all of it `over` the list, and Latest still moves nothing.
fn latest(list: List, under: f32, over: impl Fn() -> Points + 'static) -> impl IntoElement {
    let conversation = list.conversation;
    let over = computed(over);
    let cramped = move || over.get() > px(0.0) && list.height.get() < compact_height();
    let shown = computed(move || conversation.shows_latest());
    // All of it over the list, it is as tall as the blank there, which holds a taller label.
    let slot = view()
        .style_with(move |s| {
            let over = over.get();
            if over > px(0.0) {
                // A list with less room than that gives Latest all of it, so none of it is cut.
                let room = list.height.get();
                s.h(over.max(compact_height()).min(room))
                    .mt(-over.min(room))
            } else {
                s.h(compact_height()).mb(px(under))
            }
        })
        .justify_center()
        .pointer_events(nsh_core::PointerEvents::BoxNone)
        .child(when(
            move || list.bottom.get().cleared.get(),
            // Rows end above Latest, so what is behind it takes no press.
            || {
                view()
                    .absolute()
                    .inset(px(0.0))
                    .on_press(|| {})
                    .focusable(false)
                    .accessibility_elements_hidden(true)
            },
        ));
    // Made again in each visit, as the rows are: a press is its visit's alone, and Latest stays up
    // while Chat closes and reopens.
    slot.items_center().child(dynamic(move || {
        let visit = list.visit.get();
        shown.get().then(|| {
            let label = move || {
                conversation.page.with(|p| {
                    conversation.strings.with(|s| {
                        if p.writing {
                            s.with_names(Text::ChatAnsweringLatest, &p.assistant)
                        } else {
                            s.get(Text::ChatLatest)
                        }
                    })
                })
            };
            floating(label, Kind::Secondary)
                .max_h(relative(1.0))
                // Its label's line, taller than that, would lengthen the page and move the words.
                // Anywhere else a clip would only cut its shadow.
                .style_when(cramped, Styled::overflow_hidden)
                .on_press(move || {
                    if list.accepts(visit) {
                        list.latest();
                    }
                })
        })
    }))
}

/// File issue's question over the conversation: the exact card it files, Cancel first. Esc and
/// Cancel both end the review.
fn issue_question(list: List, shown: IssueQuestion) -> impl IntoElement {
    let strings = list.conversation.strings.get();
    let IssueQuestion {
        ticket,
        title,
        details,
    } = shown;
    question(
        strings.get(Text::IssueConsentTitle),
        view()
            .gap(px(8.0))
            .child(body(title))
            .child(body(details))
            .child(muted(strings.get(Text::IssueConsentConsequence))),
        (
            strings.get(Text::IssueConsentCancel),
            strings.get(Text::IssueConsentConfirm),
        ),
        || false,
        move || list.send(Input::IssueCancel(ticket)),
        move || list.send(Input::IssueFile(ticket)),
    )
}
