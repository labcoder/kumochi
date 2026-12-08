//! The Tasks tab's overview: search, then one group per state in the core's order, each with its
//! mark and count, and what the list shows before or instead of its cards.

use std::rc::Rc;

use kumochi_protocol::message::Phase;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{Ago, Group, List, Sleeping, ago};
use nsh_base::theme;
use nsh_core::element::{
    Accessible, AdaptiveColor, FontWeight, IntoElement, IntoReactive, ParentElement, ReadSignal,
    SharedString, Signal, Styled, each, px, scroll, signal, text, view, when,
};

use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::{Card, CardLine, Cards};
use crate::ui::button::{Kind, action, action_button};
use crate::ui::text::{body, muted};
use crate::ui::theme::{Size, Tone, length, text_input};

/// What both hosts' Tasks tabs show: the pump's projection and the search field's words.
#[derive(Clone, Copy)]
pub(crate) struct TasksState {
    pub(crate) cards: Signal<Cards>,
    pub(crate) search: Signal<String>,
}

impl TasksState {
    pub(crate) fn new() -> Self {
        Self {
            cards: signal(Cards::default()),
            search: signal(String::new()),
        }
    }

    /// The tab's number: the brain's count of tasks that need you.
    pub(crate) fn needs_you(self) -> u32 {
        self.cards
            .with(|c| c.counts.map_or(0, |counts| counts.needs_you))
    }
}

// shortcut: New task and pressing a card come with a task open (OSC-877 PR 4), and a Needs you
// card answers in place with the next PR; until then a card is read, not pressed. Only Browse's
// first page shows, until scrolling reads more with the window's columns (OSC-946), so "Show
// sleeping" counts the sleeping tasks on that page, not the brain's count across every page.
pub(crate) fn content(
    state: TasksState,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = Rc::new(Strings::english());
    let TasksState { cards, search } = state;
    let (searched, hide, show, unhide) = (send.clone(), send.clone(), send.clone(), send);
    let hidden = move || cards.with(|c| c.hidden);
    // Shown, and no Sleeping group carries Hide: the foot does.
    let unhidable = move || {
        cards.with(|c| {
            c.sleeping == Sleeping::Shown
                && !c.searching
                && !c.groups.iter().any(|(group, _)| *group == Group::Sleeping)
        })
    };
    let (named, footed) = (Rc::clone(&strings), Rc::clone(&strings));
    let (first, second) = status_lines(cards, search, Rc::clone(&strings));
    view()
        .size_full()
        .flex_col()
        .gap(px(16.0))
        .p(|| px(length(Size::PadPanel, 16.0)))
        .child(
            text_input()
                .label(strings.get(Text::SearchThreads))
                .placeholder(strings.get(Text::TasksSearch))
                .value(search)
                .on_change(move |words: &str| {
                    search.set(words.to_owned());
                    searched(TasksInput::Search(words.to_owned()));
                })
                .h(px(36.0))
                .px(px(12.0))
                .rounded(px(10.0))
                .bg(|| theme().secondary)
                .text_size(|| px(length(Size::TextBody, 14.0)))
                .line_height(|| px(length(Size::LeadingBody, 20.0))),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .flex_col()
                    .gap(px(20.0))
                    .pb(px(12.0))
                    .child(first)
                    .child(second)
                    .child(each(
                        move || cards.with(|c| c.groups.clone()),
                        |(group, _)| *group,
                        move |item, _| group_view(item, (cards, hide.clone()), &named),
                    ))
                    .child(when(
                        move || hidden() > 0,
                        move || {
                            let (strings, show) = (Rc::clone(&strings), show.clone());
                            view().items_center().child(
                                action_button(
                                    move || strings.counted(Text::TasksShowSleeping, hidden()),
                                    Kind::Plain,
                                    || false,
                                )
                                .on_press(move || show(TasksInput::Sleeping(Sleeping::Shown))),
                            )
                        },
                    ))
                    .child(when(unhidable, move || {
                        let hide = unhide.clone();
                        view().items_center().child(action(
                            footed.get(Text::TasksHideSleepingAll),
                            Kind::Plain,
                            || false,
                            move || hide(TasksInput::Sleeping(Sleeping::Hidden)),
                        ))
                    })),
            ),
        )
}

/// The status line and the one under it, each mounted only while it has words.
fn status_lines(
    cards: Signal<Cards>,
    search: Signal<String>,
    strings: Rc<Strings>,
) -> (impl IntoElement, impl IntoElement) {
    let lines = Rc::new(move || cards.with(|c| search.with(|words| status(c, words, &strings))));
    let line = move |second: bool| {
        let lines = Rc::clone(&lines);
        move || {
            let (first, under) = lines();
            if second { under } else { first }
        }
    };
    let (first, second) = (line(false), line(true));
    let (has_first, has_second) = (first.clone(), second.clone());
    (
        when(move || !has_first().is_empty(), move || body(first.clone())),
        when(
            move || !has_second().is_empty(),
            move || muted(second.clone()),
        ),
    )
}

/// What the list says before or instead of its cards: the state's line and the one under it.
fn status(cards: &Cards, words: &str, strings: &Strings) -> (String, String) {
    let one = |text| (strings.get(text), String::new());
    match cards.list {
        List::Offline => one(Text::ThreadsOffline),
        List::Failed => one(Text::ThreadsFailed),
        _ if cards.too_long => one(Text::ThreadSearchTooLong),
        List::Loading => one(Text::TasksLoading),
        List::Ready if !cards.groups.is_empty() || cards.hidden > 0 => Default::default(),
        List::Ready if cards.searching => {
            let quoted = strings.with_words(Text::TasksNoMatch, words.trim());
            (quoted, String::new())
        }
        List::Ready => (
            strings.get(Text::TasksNone),
            strings.get(Text::TasksNoneLine),
        ),
    }
}

fn group_view<S: Fn(TasksInput) + Clone + 'static>(
    item: ReadSignal<(Group, Vec<Card>)>,
    (shown, send): (Signal<Cards>, S),
    strings: &Rc<Strings>,
) -> impl IntoElement + use<S> {
    let hide_label = strings.get(Text::TasksHideSleeping);
    let group = item.with_untracked(|(group, _)| *group);
    // A sleeping search hit shows while Sleeping is hidden; Hide shows only for the choice.
    let hidable = move || {
        group == Group::Sleeping && shown.with(|c| c.sleeping == Sleeping::Shown && !c.searching)
    };
    let name = strings.get(match group {
        Group::NeedsYou => Text::TasksNeedsYou,
        Group::Working => Text::TasksWorking,
        Group::Done => Text::TasksDone,
        Group::Earlier => Text::TasksEarlier,
        Group::Sleeping => Text::TasksSleeping,
    });
    view()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .h(px(28.0))
                .child(mark(group))
                .child(
                    body(name)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || ink(group)),
                )
                .child(muted(move || {
                    item.with(|(_, cards)| cards.len().to_string())
                }))
                .child(view().flex_1())
                .child(when(hidable, move || {
                    let send = send.clone();
                    action_button(hide_label.clone(), Kind::Plain, || false)
                        .on_press(move || send(TasksInput::Sleeping(Sleeping::Hidden)))
                })),
        )
        .child(view().flex_col().gap(px(6.0)).child(each(
            move || item.with(|(_, cards)| cards.clone()),
            |card| card.id,
            {
                let strings = Rc::clone(strings);
                move |card, _| card_view(group, card, shown, Rc::clone(&strings))
            },
        )))
        .children((group == Group::Working).then(|| caption(strings.get(Text::TasksOneAtATime))))
}

/// A card: its mark, title and, on the right, a working task's phase, a done task's last line, or
/// when it last moved; a task that needs you shows its last line under its title.
fn card_view(
    group: Group,
    card: ReadSignal<Card>,
    shown: Signal<Cards>,
    strings: Rc<Strings>,
) -> impl IntoElement {
    let aside = move || {
        let shown_ms = shown.with(|c| c.shown_ms);
        card.with(|card| {
            let line = card.line.as_ref().map(|line| match line {
                CardLine::Phase(Phase::Thinking) => strings.get(Text::TasksThinking),
                CardLine::Phase(_) => strings.get(Text::TasksAnswering),
                CardLine::Said(said) => said.clone(),
            });
            match group {
                Group::Working | Group::Done => line,
                Group::NeedsYou | Group::Earlier | Group::Sleeping => None,
            }
            .unwrap_or_else(|| time(&strings, card.moved_ms, shown_ms))
        })
    };
    let question = move || {
        card.with(|card| match &card.line {
            Some(CardLine::Said(said)) => said.clone(),
            _ => String::new(),
        })
    };
    view()
        .flex_col()
        .gap(px(4.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .bg(|| theme().card)
        .border_1()
        .border_color(move || {
            if group == Group::NeedsYou {
                ink(group).opacity(0.5)
            } else {
                theme().card
            }
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(mark(group))
                .child(
                    body(move || card.with(|card| card.title.clone()))
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(caption(aside)),
        )
        .child(when(
            move || group == Group::NeedsYou && !question().is_empty(),
            move || muted(question).pl(px(24.0)),
        ))
}

fn caption(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

// shortcut: a card's time is read as the overview changes or the tab is entered, not on a timer;
// a clock tick comes if a card left open for hours shows a stale time.
fn time(strings: &Strings, moved_ms: i64, shown_ms: i64) -> String {
    let (text, count) = match ago(moved_ms, shown_ms) {
        Ago::Now => return strings.get(Text::TasksAgoNow),
        Ago::Minutes(n) => (Text::TasksAgoMinutes, n),
        Ago::Hours(n) => (Text::TasksAgoHours, n),
        Ago::Days(n) => (Text::TasksAgoDays, n),
        Ago::Weeks(n) => (Text::TasksAgoWeeks, n),
    };
    strings.counted(text, count)
}

/// A state's colour, for its mark and its header's name.
fn ink(group: Group) -> AdaptiveColor {
    let theme = theme();
    let tone = |tone: Tone, fallback| theme.color(tone.token()).unwrap_or(fallback);
    match group {
        Group::NeedsYou => tone(Tone::Attention, theme.destructive),
        Group::Working => tone(Tone::Info, theme.primary),
        Group::Done => theme.primary,
        Group::Earlier => theme.muted_foreground,
        Group::Sleeping => tone(Tone::SubtleForeground, theme.muted_foreground),
    }
}

/// A state's mark, a shape as well as a colour: a ringed dot, a dot, a tick, a crescent, or room
/// for one under Earlier.
fn mark(group: Group) -> impl IntoElement {
    let slot = view()
        .size(px(14.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .accessibility_elements_hidden(true);
    let glyph = |glyph: &'static str| {
        text(glyph)
            .text_size(px(12.0))
            .line_height(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || ink(group))
    };
    match group {
        Group::NeedsYou => slot.child(dot(group, 10.0)),
        Group::Working => slot
            .rounded(px(7.0))
            .border_2()
            .border_color(move || ink(group).opacity(0.35))
            .child(dot(group, 6.0)),
        Group::Done => slot.child(glyph("\u{2713}")),
        Group::Sleeping => slot.child(glyph("\u{263E}")),
        Group::Earlier => slot,
    }
}

fn dot(group: Group, size: f32) -> impl IntoElement {
    view()
        .size(px(size))
        .rounded(px(size / 2.0))
        .bg(move || ink(group))
}

#[cfg(test)]
#[path = "tasks_view/tests.rs"]
mod tests;
