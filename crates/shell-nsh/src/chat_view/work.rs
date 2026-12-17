//! The activity row: a turn's work, collapsed under its reply. Its line comes from counted facts;
//! the notes and calls are read only while it is open, and only notes are model text.

use kumochi_shell_core::runs::turn::{Entry, WorkGroup};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::Preview;
use kumochi_shell_core::threads::chat::{RowDrawing, RowKey, WorkRow, stored_work};
use nsh_base::{button, collapsible, theme};
use nsh_core::element::{
    AccessibilityRole, Accessible, IntoElement, ParentElement, Styled, View, dynamic, px, relative,
    signal, text, view,
};

use super::{Conversation, Input, List};
use crate::ui::button::{Kind, compact};
use crate::ui::control::{Pressable, clear};
use crate::ui::theme::{Size, length};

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
    if !work.tally.lists() {
        return view()
            .self_start()
            .max_w(relative(0.85))
            .px(px(6.0))
            .py(px(2.0))
            .child(caption(line))
            .child(drawings(list, work));
    }
    let visit = list.visit.get();
    let trigger = button()
        .accessibility_label(Some(line.clone().into()))
        .expanded(move || Some(open.get()))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .px(px(6.0))
        .py(px(2.0))
        .pressable(clear, || theme().foreground)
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
    view()
        .self_start()
        .max_w(relative(0.85))
        .child(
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
        .child(drawings(list, work))
}

/// A Show drawing per stored drawing the work made; the one asked for reads how far it got, with
/// its Cancel or Hide.
fn drawings(list: List, work: WorkRow) -> View {
    let strings = list.conversation.strings.get();
    let shown: Vec<RowDrawing> = work.drawings.into_iter().flatten().collect();
    let numbered = shown.len() > 1;
    let visit = list.visit.get();
    shown.into_iter().zip(1u32..).fold(
        view().flex_row().flex_wrap().items_center().gap(px(6.0)),
        |row, (drawing, n)| {
            let show = strings.counted(Text::ThreadDrawingShow, if numbered { n } else { 0 });
            let (note, label, input) = match drawing.preview {
                Some((Preview::Asking, ask)) => (
                    Some(Text::ThreadDrawingAsking),
                    strings.get(Text::ThreadDrawingCancel),
                    Input::HideDrawing(ask),
                ),
                Some((Preview::Ready, ask)) => (
                    None,
                    strings.get(Text::ThreadDrawingHide),
                    Input::HideDrawing(ask),
                ),
                Some((Preview::Unavailable, _)) => (
                    Some(Text::ThreadDrawingUnavailable),
                    show,
                    Input::ShowDrawing(drawing.scene),
                ),
                None => (None, show, Input::ShowDrawing(drawing.scene)),
            };
            let row = match note {
                Some(note) => row.child(caption(strings.get(note))),
                None => row,
            };
            row.child(
                compact(label, Kind::Link, move || !list.active.get()).on_press(move || {
                    if list.accepts(visit) {
                        list.send(input.clone());
                    }
                }),
            )
        },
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
