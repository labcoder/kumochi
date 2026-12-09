//! The open task's stopped line: why its latest run stopped, and Carry on.

use std::rc::Rc;

use kumochi_protocol::message::RunId;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, ElementRef, IntoElement, ParentElement, Styled, effect, px, signal, view, when,
};

use super::TasksState;
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::{Opened, Stopped, StoppedBy};
use crate::ui::button::{Kind, action};
use crate::ui::text::body;
use crate::ui::theme::{Size, length};

/// Mounted under a task's head while its latest run is stopped. Carry on is spent once per
/// projection, refused or not, and hands the focus to the box, where a question may open.
pub(crate) fn stopped_line(
    state: TasksState,
    send: impl Fn(TasksInput) + Clone + 'static,
    field: ElementRef,
) -> impl IntoElement {
    let cards = state.cards;
    let stopped = move || {
        cards.with(|c| match &c.open {
            Opened::Task { stopped, .. } => stopped.clone(),
            Opened::Overview | Opened::New => None,
        })
    };
    when(
        move || stopped().is_some(),
        move || {
            let strings = Rc::new(Strings::english());
            let used = signal(None::<RunId>);
            // A new projection (a question closed with its task done, a reconnect) offers it again.
            effect(move || {
                cards.with(|_| ());
                used.set(None);
            });
            let words = Rc::clone(&strings);
            let send = send.clone();
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(|| px(length(Size::PadPanel, 16.0)))
                .pt(px(8.0))
                .child(
                    body(move || stopped().map_or_default(|s| line(&words, &s)))
                        .flex_1()
                        .accessibility_live_region(|| LiveRegion::Polite),
                )
                .child(action(
                    strings.get(Text::TaskCarryOn),
                    Kind::Primary,
                    move || stopped().is_none_or(|s| used.get() == Some(s.run)),
                    move || {
                        let Some(s) = stopped() else {
                            return;
                        };
                        if used.get_untracked() != Some(s.run) {
                            used.set(Some(s.run));
                            field.focus();
                            send(TasksInput::CarryOn);
                        }
                    },
                ))
        },
    )
}

fn line(strings: &Strings, stopped: &Stopped) -> String {
    match &stopped.by {
        StoppedBy::Task(title) if !title.is_empty() => {
            strings.with_task(Text::TaskStoppedForTask, title)
        }
        StoppedBy::Chat => strings.get(Text::TaskStoppedForChat),
        StoppedBy::Task(_) | StoppedBy::Unknown => strings.get(Text::TaskStopped),
    }
}
