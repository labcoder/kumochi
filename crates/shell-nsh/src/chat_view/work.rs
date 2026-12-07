//! The activity row: a turn's work, collapsed under its reply. Its line comes from counted facts;
//! the notes and calls are read only while it is open, and only notes are model text.

use kumochi_shell_core::runs::turn::{Entry, WorkGroup};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::{RowKey, WorkRow, stored_work};
use nsh_base::{button, collapsible, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, ComponentBuilder, IntoElement, ParentElement, Styled, View,
    dynamic, px, relative, signal, text, view,
};

use super::{Conversation, List};
use crate::platform::settings_view::{focus_ring, length};
use crate::ui::theme::Size;

pub(super) fn row(list: List, key: RowKey, work: WorkRow) -> View {
    let c = list.conversation;
    let strings = c.strings.get();
    // A row that opened by itself keeps that through the handoff to its stored row.
    let initial = c.opened.with(|opened| {
        if work.opens {
            *opened.entry(key).or_insert(true)
        } else {
            opened.get(&key).copied().unwrap_or(false)
        }
    });
    let open = signal(initial);
    let line = work.now.map_or_else(
        || strings.work_summary(work.tally),
        |tool| strings.work_now(tool),
    );
    let visit = list.visit.get();
    let trigger = button()
        .accessibility_label(Some(line.clone().into()))
        .expanded(move || Some(open.get()))
        .focus_visible(focus_ring)
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .px(px(6.0))
        .py(px(2.0))
        .bg(|| theme().background.opacity(0.0))
        .on_press(move || {
            if list.accepts(visit) {
                let now = !open.get_untracked();
                open.set(now);
                c.opened.with(|opened| opened.insert(key, now));
            }
        })
        .child(
            view()
                .accessibility_elements_hidden(true)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(caption(move || if open.get() { "▾" } else { "▸" }))
                .child(caption(line)),
        );
    view().self_start().max_w(relative(0.85)).child(
        collapsible()
            .open(open)
            .content(
                view()
                    .pl(px(20.0))
                    .pt(px(4.0))
                    .gap(px(4.0))
                    .child(dynamic(move || {
                        if open.get() {
                            entries(c, key, work)
                        } else {
                            view()
                        }
                    })),
            )
            .child(trigger),
    )
}

/// The open row's entries: live ones from the turn, stored ones from the window.
fn entries(c: Conversation, key: RowKey, work: WorkRow) -> View {
    let run = work.run;
    let group = match (key, work.events, c.life.get()) {
        (_, Some(events), _) => c
            .chat
            .with(|chat| chat.read(|threads, _, _| stored_work(threads, run, events))),
        (RowKey::Work(_, n), None, Some(life)) => {
            c.live.get();
            c.chat.with(|chat| {
                chat.answer_text(life, run, |shown| {
                    shown
                        .and_then(|s| s.turn.groups().get(usize::try_from(n).ok()?))
                        .map_or_else(WorkGroup::default, |(_, group)| group.clone())
                })
            })
        }
        _ => WorkGroup::default(),
    };
    let strings = c.strings.get();
    group
        .entries()
        .iter()
        .fold(view().gap(px(4.0)), |list, entry| {
            list.child(match entry {
                Entry::Note(note) => text(note.clone())
                    .select_text()
                    .accessible(true)
                    .role(AccessibilityRole::Text)
                    .text_size(|| px(length(Size::TextBody, 14.0)))
                    .line_height(|| px(length(Size::LeadingBody, 20.0)))
                    .text_color(|| theme().muted_foreground)
                    .into_element(),
                Entry::Call { tool, outcome, .. } => {
                    caption(strings.work_call(*tool, *outcome)).into_element()
                }
                Entry::Steps(count) => {
                    caption(strings.counted(Text::WorkSteps, *count)).into_element()
                }
            })
        })
}

fn caption(
    line: impl nsh_core::element::IntoReactive<nsh_core::element::SharedString>,
) -> impl IntoElement {
    text(line)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}
