//! A task's Rename and Delete…: the open task's name row and its editor, a card's delete line,
//! and the Delete… question both of them ask. The pump decides; these only show its answer.

use std::rc::Rc;

use kumochi_protocol::message::ThreadId;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Pending;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, FluentBuilder, Interactive, IntoElement, ParentElement, Styled, effect,
    element_ref, px, request_animation_frame, signal, use_context, view, when,
};
use nsh_core::{EllipsizeMode, LiveRegion, RevealOptions, SubmitBehavior};

use super::{Face, TasksState, caption};
use crate::platform::shell::chat::TasksInput;
use crate::ui::button::{Kind, compact};
use crate::ui::control::{RING_REACH, focus_ring};
use crate::ui::focus;
use crate::ui::question::question;
use crate::ui::text::{self, before_buttons, body, heading, muted_on_card};
use crate::ui::theme::{Size, length, text_input};
use crate::words::catalog;

/// The open task's name with Rename and Delete… beside it, or its editor while Rename is open,
/// over the line that says why Delete… waits or that the last delete was refused. `open` is the
/// task the head shows, which Next can change under it.
pub(super) fn name_row(
    state: TasksState,
    open: impl Fn() -> Option<(ThreadId, String)> + Copy + 'static,
    short: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let TasksState {
        cards,
        asking,
        renaming,
        name,
        ..
    } = state;
    let id = move || open().map(|(id, _)| id);
    let editing = move || renaming.with(|r| r.is_some_and(|(thread, _)| Some(thread) == id()));
    // Closing the editor hands the focus back to Rename, which the editor replaced.
    let rename = element_ref();
    let was = signal(false);
    effect(move || {
        let now = editing();
        if was.get_untracked() && !now {
            drop(request_animation_frame(move |_| rename.focus()));
        }
        was.set(now);
    });
    let note = move || {
        cards.with(|c| {
            if id().is_some_and(|id| c.pending(id) == Pending::DeleteFailed) {
                Some(Text::ThreadDeleteFailed)
            } else if c.deletes_full {
                Some(Text::ThreadDeletesFull)
            } else {
                None
            }
        })
    };
    let (rename_label, delete_label) = (
        strings.get(Text::RenameThread),
        strings.get(Text::TasksDelete),
    );
    let start = {
        let report = send.clone();
        move || {
            if let Some((id, title)) = open() {
                name.set(title);
                renaming.set(Some((id, None)));
                report(TasksInput::RenameStarted { thread: id });
            }
        }
    };
    view()
        .flex_col()
        .gap(px(4.0))
        .child(when(
            move || !editing(),
            move || {
                let title = move || open().map_or_default(|(_, title)| title);
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .tooltip(text::note(move || title().into()))
                            .child(
                                heading(title, Size::TextTitle, Size::LeadingTitle)
                                    .number_of_lines(move || if short() { 1u32 } else { 2 })
                                    .text_overflow(EllipsizeMode::Tail),
                            ),
                    )
                    .child(
                        compact(rename_label.clone(), Kind::Secondary, || false)
                            .element_ref(&rename)
                            .on_press(start.clone()),
                    )
                    .child(
                        compact(delete_label.clone(), Kind::Destructive, move || {
                            cards.with(|c| c.deletes_full)
                        })
                        .on_press(move || asking.set(id())),
                    )
            },
        ))
        .child(when(editing, move || editor(state, id, send.clone())))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(when(
                    move || note().is_some(),
                    move || {
                        let strings = Rc::clone(&strings);
                        caption(move || note().map_or_default(|text| strings.get(text)))
                    },
                )),
        )
}

/// The open task's name as a field, focused with its words selected: Enter or Save sends them,
/// Esc goes to the pump's order, Cancel closes it, and the line under it says why the pump
/// didn't send them.
fn editor(
    state: TasksState,
    id: impl Fn() -> Option<ThreadId> + Copy + 'static,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let TasksState { renaming, name, .. } = state;
    let (row, field) = (element_ref(), element_ref());
    drop(request_animation_frame(move |_| {
        field.focus();
        field.select_all();
        row.reveal(RevealOptions::default().animated(false));
    }));
    let escape = use_context::<focus::Escape>();
    let ended = send.clone();
    let save = move || {
        if let Some(thread) = id() {
            send(TasksInput::Rename {
                thread,
                title: name.get_untracked(),
            });
        }
    };
    let pressed = save.clone();
    view()
        .flex_col()
        .gap(px(4.0))
        .child(
            view()
                .element_ref(&row)
                .mt(px(-RING_REACH))
                .pt(px(RING_REACH))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text_input()
                        .element_ref(&field)
                        .label(strings.get(Text::RenameThread))
                        .value(name)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_change(move |words: &str| {
                            name.set(words.to_owned());
                            renaming.update(|editing| {
                                if let Some((_, notice)) = editing {
                                    *notice = None;
                                }
                            });
                        })
                        .on_submit(move |_: &str| save())
                        .on_key_press(move |key: &str| {
                            if key == "Escape"
                                && let Some(focus::Escape(escape)) = &escape
                            {
                                escape();
                            }
                        })
                        .flex_1()
                        .h(px(36.0))
                        .px(px(12.0))
                        .rounded(px(10.0))
                        .bg(|| theme().secondary)
                        .focus_visible(focus_ring)
                        .text_size(|| px(length(Size::TextBody, 14.0)))
                        .line_height(|| px(length(Size::LeadingBody, 20.0))),
                )
                .child(
                    compact(strings.get(Text::SaveRename), Kind::Primary, || false)
                        .on_press(pressed),
                )
                .child(
                    compact(strings.get(Text::CancelRename), Kind::Secondary, || false).on_press(
                        move || {
                            if let Some(thread) = id() {
                                ended(TasksInput::RenameEnded { thread });
                            }
                            renaming.set(None);
                        },
                    ),
                ),
        )
        .child(
            caption(move || {
                renaming
                    .with(|editing| editing.and_then(|(_, notice)| notice))
                    .map_or_default(|text| strings.get(text))
            })
            .accessibility_live_region(|| LiveRegion::Polite)
            .text_color(|| theme().destructive),
        )
}

/// What a card's delete line says, if anything.
pub(super) fn pending_text(pending: Pending) -> Option<Text> {
    match pending {
        Pending::None => None,
        Pending::Deleting => Some(Text::ThreadDeleting),
        Pending::DeleteFailed => Some(Text::ThreadDeleteFailed),
    }
}

/// A card's delete, under its lines: Deleting…, or the refusal with Try again, which asks again.
pub(super) fn pending_line(
    state: TasksState,
    id: ThreadId,
    pending: impl Fn() -> Pending + Copy + 'static,
    face: Face,
) -> impl IntoElement {
    let strings = catalog();
    let asking = state.asking;
    view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .child(when(
            move || pending() != Pending::None,
            move || {
                let (said, again) = (Rc::clone(&strings), strings.get(Text::ThreadDeleteAgain));
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .pt(px(6.0))
                    .pl(px(24.0))
                    .child(
                        before_buttons(caption(move || {
                            pending_text(pending()).map_or_default(|t| said.get(t))
                        }))
                        .when(face == Face::List, |line| line.text_color(muted_on_card)),
                    )
                    .child(when(
                        move || pending() == Pending::DeleteFailed,
                        move || {
                            compact(again.clone(), Kind::Destructive, || false)
                                .on_press(move || asking.set(Some(id)))
                        },
                    ))
            },
        ))
}

/// The Delete… question for the task `asking` names, Cancel first and focused. Delete takes the
/// question before it posts, so a second press finds nothing to confirm, and `confirmed` moves
/// the focus off the control the delete takes away. Delete waits while every slot is held.
pub(crate) fn delete_question(
    state: TasksState,
    send: impl Fn(TasksInput) + Clone + 'static,
    confirmed: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let TasksState { cards, asking, .. } = state;
    when(
        move || asking.get().is_some(),
        move || {
            let strings = catalog();
            let (send, confirmed) = (send.clone(), confirmed.clone());
            let assistant = cards.with_untracked(|c| c.assistant.clone());
            question(
                strings.get(Text::DeleteThreadTitle),
                body(strings.delete_body(&assistant)),
                (
                    strings.get(Text::DeleteThreadCancel),
                    strings.get(Text::DeleteThread),
                ),
                move || cards.with(|c| c.deletes_full),
                move || asking.set(None),
                move || {
                    if let Some(thread) = asking.get_untracked() {
                        asking.set(None);
                        send(TasksInput::Delete(thread));
                        confirmed();
                    }
                },
            )
        },
    )
}
