//! Previous tasks, More tasks and Retry: the turns Browse offers on the page it shows, under the
//! overview or, with a task open in a wide window, in the sidebar.

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::Turn;
use nsh_core::LiveRegion;
use nsh_core::geometry::Length;
use nsh_core::element::{
    Accessible, Element, IntoElement, ParentElement, Signal, Styled, element_ref, px, view, when,
};

use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::{Cards, Pager};
use crate::ui::button::{Kind, action_button};
use crate::ui::focus::{self, keep_focus};
use crate::ui::text::muted;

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
    let strings = Strings::english();
    let failed = strings.get(Text::TasksPageFailed);
    // The live line stays mounted and empty while turns are offered, so a failure changes its
    // text, which every reader announces; a line mounted already holding it is only read on
    // arrival by some.
    // shortcut: a page offering no turn mounts the line with its failure, so VoiceOver may skip
    // it; give the tab one live line once a check shows Narrator ignores an empty one.
    let failing = move || offered().is_some_and(|pager| pager.paging.retry);
    let said = move || {
        if failing() {
            failed.clone()
        } else {
            String::new()
        }
    };
    view()
        .flex_col()
        .items_center()
        .child(when(
            move || offered().is_some(),
            move || {
                view()
                    .accessibility_live_region(|| LiveRegion::Polite)
                    .overflow_hidden()
                    .h(move || {
                        if failing() {
                            Length::Auto
                        } else {
                            px(0.0).into()
                        }
                    })
                    .child(muted(said.clone()).text_center())
            },
        ))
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
