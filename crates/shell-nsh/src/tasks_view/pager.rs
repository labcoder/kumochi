//! Previous tasks, More tasks and Retry: the turns Browse offers on the page it shows, under the
//! overview or, with a task open in a wide window, in the sidebar. A narrowed search's line shows
//! in the same place.

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{List, Open};
use kumochi_shell_core::threads::Turn;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, Element, IntoElement, ParentElement, Signal, Styled, element_ref, px, view, when,
};
use nsh_core::geometry::Length;

use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::{Cards, Opened, Pager};
use crate::ui::button::{Kind, action_button};
use crate::ui::focus::{self, keep_focus};
use crate::ui::text::muted;
use crate::words::catalog;

/// `placed` says whether the turns show here while the tab shows its open target.
pub(super) fn pager(
    cards: Signal<Cards>,
    placed: fn(Open) -> bool,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let offered = move || {
        cards.with(|c| {
            c.pager
                .as_deref()
                .filter(|pager| placed(pager.open))
                .cloned()
        })
    };
    let strings = catalog();
    let (failed, narrow) = (
        strings.get(Text::TasksPageFailed),
        strings.get(Text::TasksNarrow),
    );
    // The live line stays mounted, empty and folded away, so a failure, with turns or none, or a
    // narrowed search changes its text, which every reader announces; a line mounted already
    // holding it is only read on arrival by some. A narrowed search offers no turn.
    let failing = move || offered().is_some_and(|pager| pager.paging.retry);
    let narrowed = move || cards.with(|c| c.list == List::Narrow && placed(open(&c.open)));
    let said = move || {
        if failing() {
            failed.clone()
        } else if narrowed() {
            narrow.clone()
        } else {
            String::new()
        }
    };
    view()
        .flex_col()
        .items_center()
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .overflow_hidden()
                .h(move || {
                    if failing() || narrowed() {
                        Length::Auto
                    } else {
                        px(0.0).into()
                    }
                })
                .child(muted(said).text_center()),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(button(offered, Turn::Previous, &strings, send.clone()))
                .child(button(offered, Turn::More, &strings, send.clone()))
                .child(button(offered, Turn::Retry, &strings, send)),
        )
}

fn open(opened: &Opened) -> Open {
    match opened {
        Opened::Overview => Open::Overview,
        Opened::New => Open::New,
        Opened::Task { id, .. } => Open::Task(*id),
    }
}

/// One turn's button, there while the shown page offers it and disabled while a read is out. If
/// it held the focus as it goes or waits, the focus moves to the tab.
fn button(
    offered: impl Fn() -> Option<Pager> + Copy + 'static,
    turn: Turn,
    strings: &Strings,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let offers = move || {
        offered().is_some_and(|pager| match turn {
            Turn::Previous => pager.paging.previous,
            Turn::More => pager.paging.next,
            Turn::Retry => pager.paging.retry,
        })
    };
    let label = strings.get(match turn {
        Turn::Previous => Text::TasksPrevious,
        Turn::More => Text::TasksMore,
        Turn::Retry => Text::Retry,
    });
    let part = element_ref();
    let waits = move || offered().is_none_or(|pager| pager.loading);
    keep_focus(part, move || offers() && !waits(), focus::home());
    when(offers, move || {
        let send = send.clone();
        view()
            .element_ref(&part)
            .child(
                action_button(label.clone(), Kind::Link, waits).on_press(move || {
                    if let Some(pager) = offered() {
                        send(TasksInput::Page(Box::new(pager), turn));
                    }
                }),
            )
    })
}
