//! The Tasks tab in a wide window: the overview's count tiles over its columns, and the sidebar a
//! task open brings in. Both read the same groups the panel's list shows.

use std::rc::Rc;

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{self, Column, Group, Open, Pending};
use nsh_base::{button, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, FontWeight, Interactive, IntoElement,
    ParentElement, ReadSignal, Signal, Styled, each, element_ref, px, scroll, text, view, when,
};

use super::{Face, TasksState, caption, edits, group_name, group_view, ink, line_of, mark, time};
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::{Card, Cards};
use crate::ui::button::{Kind, action};
use crate::ui::control::{Pressable, clear};
use crate::ui::focus::{self, keep_focus};
use crate::ui::text::{body, muted};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// The cards `group` holds on this page.
fn held(cards: &Cards, group: Group) -> Vec<Card> {
    cards
        .groups
        .iter()
        .find(|(shown, _)| *shown == group)
        .map_or_else(Vec::new, |(_, cards)| cards.clone())
}

/// The wide overview: a count tile per column over the columns, each stacking its groups.
pub(super) fn board<S: Fn(TasksInput) + Clone + 'static>(
    state: TasksState,
    send: S,
    strings: &Rc<Strings>,
    part: ElementRef,
) -> impl IntoElement + use<S> {
    let cards = state.cards;
    let shown =
        move || cards.with(|c| tasks::columns(c.groups.iter().map(|(group, _)| *group)).to_vec());
    let (tiled, strings) = (Rc::clone(strings), Rc::clone(strings));
    view()
        .flex_col()
        .element_ref(&part)
        .gap(px(24.0))
        .child(view().flex_row().gap(px(8.0)).child(each(
            shown,
            |column| *column,
            move |column, _| tile(column.with_untracked(|c| *c), cards, &tiled),
        )))
        .child(view().flex_row().items_start().gap(px(16.0)).child(each(
            shown,
            |column| *column,
            move |column, _| {
                column_view(
                    column.with_untracked(|c| *c),
                    (state, send.clone()),
                    &strings,
                )
            },
        )))
}

/// A column's count: every listed task it would show, Earlier's under Done's, not only this page's.
fn tile(column: Column, cards: Signal<Cards>, strings: &Rc<Strings>) -> impl IntoElement + use<> {
    let group = column.groups()[0];
    let count = move || {
        let held = cards.with(|c| column.count(c.tally.held()));
        u32::try_from(held).unwrap_or(u32::MAX)
    };
    let (named, strings) = (Rc::clone(strings), Rc::clone(strings));
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(2.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .bg(|| theme().card)
        .role(AccessibilityRole::Group)
        .label(move || named.task_tile(group_name(group), count()))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .accessibility_elements_hidden(true)
                .child(mark(group))
                .child(
                    text(move || count().to_string())
                        .text_size(px(17.0))
                        .line_height(px(22.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(|| theme().foreground),
                ),
        )
        .child(
            caption(strings.get(group_name(group)))
                .text_color(move || ink(group))
                .accessibility_elements_hidden(true),
        )
}

/// A column: its first group's header always, with 0 when empty, and Earlier under Done once it
/// holds cards.
fn column_view<S: Fn(TasksInput) + Clone + 'static>(
    column: Column,
    (state, send): (TasksState, S),
    strings: &Rc<Strings>,
) -> impl IntoElement + use<S> {
    let cards = state.cards;
    let strings = Rc::clone(strings);
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(20.0))
        .child(each(
            move || {
                cards.with(|c| {
                    let mut stacked = Vec::new();
                    for (at, &group) in column.groups().iter().enumerate() {
                        let held = held(c, group);
                        if at == 0 || !held.is_empty() {
                            stacked.push((group, held));
                        }
                    }
                    stacked
                })
            },
            |(group, _)| *group,
            move |item, _| group_view(item, (state, send.clone()), &strings, Face::Column),
        ))
}

/// A column's card: its title, its line, then when it last moved and Open. The whole card opens
/// its task, a Needs you one too: the window opens it beside the sidebar instead of answering in
/// place.
// shortcut: a working card leaves out when its run started, which no fact the shell holds says.
pub(super) fn column_card<S: Fn(TasksInput) + Clone + 'static>(
    group: Group,
    card: ReadSignal<Card>,
    strings: &Rc<Strings>,
    (state, send): (TasksState, S),
) -> impl IntoElement + use<S> {
    let id = card.with_untracked(|card| card.id);
    let pending = move || card.with(|card| card.pending);
    let lined = Rc::clone(strings);
    let line = move || card.with(|card| line_of(card, &lined));
    let timed = Rc::clone(strings);
    let foot = move || {
        let shown_ms = state.cards.with(|c| c.shown_ms);
        if group == Group::Working {
            return String::new();
        }
        card.with(|card| time(&timed, card.moved_ms, shown_ms))
    };
    let (named, said_line, said_foot, has_line) =
        (Rc::clone(strings), line.clone(), foot.clone(), line.clone());
    let head = button()
        .accessibility_label(move || {
            let title = card.with(|card| card.title.clone());
            let said = match edits::pending_text(pending()) {
                Some(text) => named.get(text),
                None => Some(said_line())
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(&said_foot),
            };
            Some(named.task_card(&title, group_name(group), &said).into())
        })
        .rounded(px(8.0))
        .disabled(move || pending() == Pending::Deleting)
        .pressable(clear, || theme().foreground)
        .on_press(move || send(TasksInput::Open(Open::Task(id))))
        .child(
            view()
                .flex_col()
                .gap(px(4.0))
                .child(
                    body(move || card.with(|card| card.title.clone()))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(when(
                    move || !has_line().is_empty(),
                    move || muted(line.clone()),
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .pt(px(6.0))
                        .child(caption(foot).flex_1())
                        .child(
                            body(strings.get(Text::TasksOpen))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(|| theme().primary)
                                .accessibility_elements_hidden(true),
                        ),
                ),
        );
    view()
        .flex_col()
        .px(px(14.0))
        .py(px(12.0))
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
        .child(head)
        .child(edits::pending_line(state, id, pending, Face::Column))
        .child(super::notice_line(state, id, strings, Face::Column))
}

/// The sidebar a task open brings into a wide window: Overview on top, then the overview's groups
/// in its order, each task a row that opens it, the open one selected. Nothing while not `wide`.
pub(crate) fn sidebar(
    state: TasksState,
    wide: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    // Narrowing takes the sidebar away; the focus in it moves to the tab.
    let part = element_ref();
    keep_focus(part, wide, focus::home());
    when(wide, move || {
        let strings = catalog();
        let (back, send, turn) = (send.clone(), send.clone(), send.clone());
        let cards = state.cards;
        let overview = strings.get(Text::TasksOverview);
        // A reader reaching this list's edge turns the shown page, as the overview's does.
        let seam = super::reader::Seam::new(state);
        let list_at = element_ref();
        view()
            .element_ref(&part)
            .w(|| px(length(Size::SidebarTasks, 220.0)))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(|| theme().border)
            .child(
                seam.bind(
                    scroll()
                        .size_full()
                        .native_id("tasks:sidebar")
                        .element_ref(&list_at),
                    list_at,
                    cards,
                    state,
                    |open| open != Open::Overview,
                    turn.clone(),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(px(16.0))
                        .px(px(8.0))
                        .py(px(16.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .child(muted("\u{2039}").accessibility_elements_hidden(true))
                                .child(action(
                                    overview,
                                    Kind::Link,
                                    || false,
                                    move || {
                                        back(TasksInput::Open(Open::Overview));
                                    },
                                )),
                        )
                        .child(each(
                            move || cards.with(|c| c.groups.clone()),
                            |(group, _)| *group,
                            move |item, _| side_group(item, (state, send.clone()), &strings),
                        ))
                        .child(super::pager::pager(
                            cards,
                            |open| open != Open::Overview,
                            turn,
                        )),
                ),
            )
    })
}

fn side_group<S: Fn(TasksInput) + Clone + 'static>(
    item: ReadSignal<(Group, Vec<Card>)>,
    (state, send): (TasksState, S),
    strings: &Rc<Strings>,
) -> impl IntoElement + use<S> {
    let group = item.with_untracked(|(group, _)| *group);
    let strings = Rc::clone(strings);
    view()
        .flex_col()
        .gap(px(2.0))
        .child(
            caption(strings.get(group_name(group)))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || ink(group))
                .role(AccessibilityRole::Header)
                .px(px(8.0))
                .pb(px(4.0)),
        )
        .child(each(
            move || item.with(|(_, cards)| cards.clone()),
            |card| card.id,
            move |card, _| side_row(group, card, Rc::clone(&strings), (state, send.clone())),
        ))
}

/// A sidebar row: the task's mark and title over its phase while working, or when it last moved.
fn side_row(
    group: Group,
    card: ReadSignal<Card>,
    strings: Rc<Strings>,
    (state, send): (TasksState, impl Fn(TasksInput) + Clone + 'static),
) -> impl IntoElement {
    let id = card.with_untracked(|card| card.id);
    let selected = move || state.cards.with(|c| c.open.task() == Some(id));
    let lined = Rc::clone(&strings);
    let under = move || {
        let shown_ms = state.cards.with(|c| c.shown_ms);
        card.with(|card| match group {
            Group::Working => line_of(card, &lined),
            _ => time(&lined, card.moved_ms, shown_ms),
        })
    };
    let title = move || card.with(|card| card.title.clone());
    let said = under.clone();
    button()
        .accessibility_label(move || {
            Some(
                strings
                    .task_card(&title(), group_name(group), &said())
                    .into(),
            )
        })
        .selected(selected)
        .rounded(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .pressable(
            move || {
                if selected() {
                    theme().secondary
                } else {
                    clear()
                }
            },
            || theme().foreground,
        )
        .on_press(move || send(TasksInput::Open(Open::Task(id))))
        .child(
            view()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .child(view().pt(px(3.0)).child(mark(group)))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(body(title).text_color(move || {
                            if group == Group::Earlier {
                                theme().muted_foreground
                            } else {
                                theme().foreground
                            }
                        }))
                        .child(caption(under)),
                ),
        )
}
