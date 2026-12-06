//! A bounded virtual transcript of the current conversation.

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_protocol::message::ThreadId;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::chat::{AnswerHandoff, Day, Notice, Row, RowKey, Tail};
use nsh_core::element::{
    Accessible, Interactive, IntoElement, ListLayout, Memo, ParentElement, SharedString, Signal,
    Stored, Styled, computed, dynamic, px, request_animation_frame, signal, stored, view,
    virtual_list,
};
use std::rc::Rc;
use std::sync::Arc;
use time::{Date, UtcDateTime, macros::format_description};

use super::settings_view::focus_ring;
use super::shell::chat::{Chat, Visit};

#[cfg(test)]
#[path = "chat_view/publication_tests.rs"]
mod publication_tests;
#[path = "chat_view/row.rs"]
mod row;

const EPOCH_DAY: i32 = UtcDateTime::UNIX_EPOCH.to_julian_day();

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

fn date_label(day: Day, strings: &Strings) -> String {
    let today = local_day(UtcDateTime::now().unix_timestamp() * 1_000);
    date_label_on(day, today, strings)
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
            .and_then(|date| {
                date.format(format_description!(
                    "[month repr:short] [day padding:none], [year]"
                ))
                .ok()
            })
            .unwrap_or_default()
    }
}

#[derive(PartialEq)]
struct Page {
    life: Option<(u64, ThreadId)>,
    rows: Vec<(RowKey, Row)>,
    alias: Option<AnswerHandoff>,
    tail: Tail,
    assistant: String,
}

#[derive(Clone, Copy)]
pub(crate) struct Conversation {
    chat: Stored<Chat>,
    page: Signal<Page>,
    life: Memo<Option<(u64, ThreadId)>>,
    version: Stored<u64>,
    live: Signal<u64>,
    scheduled: Stored<bool>,
    strings: Stored<Rc<Strings>>,
}

impl Conversation {
    pub(crate) fn new(chat: Chat) -> Self {
        let page = signal(Self::page(&chat));
        Self {
            page,
            life: computed(move || page.with(|p| p.life)),
            version: stored(chat.version()),
            chat: stored(chat),
            live: signal(0),
            scheduled: stored(false),
            strings: stored(Rc::new(Strings::english())),
        }
    }

    fn page(chat: &Chat) -> Page {
        let (rows, tail, assistant) = chat.read(|threads, rows, _| {
            (
                rows.rows().to_vec(),
                threads.chat_tail(),
                threads
                    .settings
                    .as_ref()
                    .map_or(DEFAULT_ASSISTANT_NAME, |s| s.assistant_name.as_str())
                    .to_owned(),
            )
        });

        Page {
            life: chat.reading_life(),
            rows,
            tail,
            assistant,
            alias: chat.handoff(),
        }
    }

    pub(crate) fn changed(self) {
        let life = self.chat.with(|chat| chat.reading_life());
        if life.is_none() || self.life.get_untracked() != life {
            self.publish();
            return;
        }
        if !self.scheduled.replace(true) {
            request_animation_frame(move |_| {
                self.scheduled.replace(false);
                self.publish();
            });
        }
    }

    fn publish(self) {
        let page = self.chat.with(|chat| {
            (self.version.replace(chat.version()) != chat.version()).then(|| Self::page(chat))
        });
        if let Some(page) = page {
            self.page.set(page);
        }
        self.live.update(|n| *n = n.wrapping_add(1));
    }

    fn body(self, key: RowKey) -> (SharedString, bool) {
        if self.life.get().is_none() {
            return Default::default();
        }
        if matches!(key, RowKey::Answer(_)) {
            self.live.get();
        }
        self.chat.with(|chat| {
            chat.read(|threads, _, shown| match key {
                RowKey::Day(day) => (self.strings.with(|s| date_label(day, s)).into(), false),
                RowKey::Answer(run) => shown
                    .filter(|s| s.run == run)
                    .map_or_default(|s| (Arc::<str>::from(s.text.as_str()).into(), s.cut)),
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

pub(crate) fn content(
    c: Conversation,
    active: impl Fn() -> bool + 'static,
    visit: Signal<Option<Visit>>,
    retry: impl Fn(Visit) + 'static,
) -> impl IntoElement {
    let active = computed(active);
    let retry = stored(retry);
    let newest = computed(move || c.page.with(|p| p.tail == Tail::Newest));
    dynamic(move || {
        let list = virtual_list(
            move || c.page.with(|p| p.rows.len()),
            move |at| {
                dynamic(move || {
                    c.page.with(|p| {
                        let &(key, row) = p.rows.get(at.index())?;
                        let displayed = if matches!(key, RowKey::Notice(Notice::ReadFailed(_), _)) {
                            visit.get()
                        } else {
                            None
                        };
                        Some(view().py(px(4.0)).child(row::row(
                            c.strings.get(),
                            &p.assistant,
                            key,
                            row,
                            move || c.body(key),
                            move || {
                                if active.get_untracked()
                                    && let Some(entered) = &displayed
                                    && visit
                                        .with_untracked(|current| current.as_ref() == Some(entered))
                                {
                                    retry.with(|retry| retry(entered.clone()));
                                }
                            },
                        )))
                    })
                })
            },
        )
        .keys(move || {
            c.page.with(|p| {
                p.rows
                    .iter()
                    .map(|&(key, _)| match (key, p.alias) {
                        (RowKey::Event(event), Some(handoff)) if handoff.event == event => {
                            RowKey::Answer(handoff.run)
                        }
                        _ => key,
                    })
                    .collect::<Vec<_>>()
            })
        })
        .estimated_item_size(px(48.0))
        .content_padding_x(px(20.0))
        .content_padding_top(px(16.0))
        .content_padding_bottom(px(8.0))
        .initial_scroll_at_end()
        .size_full()
        .focusable(move || active.get())
        .label(move || {
            c.page.with(|p| {
                c.strings
                    .with(|s| s.with_names(Text::ChatConversation, &p.assistant))
            })
        })
        .focus_visible(focus_ring);
        if newest.get() {
            list.follow_end(px(1.0))
        } else {
            list
        }
    })
}
