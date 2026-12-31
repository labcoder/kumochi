//! The quit question's native admission, keyboard focus, and withdrawal receipt.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::strings::Text;
use nsh_base::{checkbox, theme};
use nsh_core::JsonValue;
use nsh_core::desktop::{WindowAttributes, WindowKind, WindowLevel, WindowPosition};
use nsh_core::element::desktop::{
    WindowRef, cancel_quit_request, current_window, displays, open_window, window,
};
use nsh_core::element::{
    ComponentBuilder, ElementRef, IntoElement, Owner, ParentElement, Signal, Styled, effect,
    element_ref, font_scale, native, on_key, px, signal, size, spawn, text, timer, view, when,
};

use crate::platform::app::{APP_SHOWN_BY, ask};
use crate::platform::shell::ANSWER;
use crate::platform::shell::NativeEvent;
use crate::platform::shell::tray::{Ask, Decision, Reply, Ticket};
use crate::platform::{ADOPTED, Host as _, Os, Panels as _, QUIT_MARKER};
use crate::ui::control::focus_ring;
use crate::ui::question;
use crate::ui::text::{body, muted};
use crate::words::catalog;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Opening,
    Ready,
    Saving,
    SaveFailed,
    Closing,
}

/// The question's frame, under its `title`: fixed in size, its close press and Escape answered as
/// Cancel, and at the dock's level, so the open dock doesn't cover it.
pub(super) fn attributes(title: Text) -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.title = Some(catalog().with_app(title));
    attributes.resizable = Some(false);
    attributes.minimizable = Some(false);
    attributes.close_on_press = Some(false);
    attributes.close_on_escape = Some(false);
    attributes.level = Some(WindowLevel::AboveDock);
    attributes
}

pub(super) struct QuitQuestion {
    root: Owner,
    natives: Sender<NativeEvent>,
    window: RefCell<Option<WindowRef>>,
    status: Signal<Option<(Ticket, Status)>>,
    suppress: Signal<bool>,
}

impl QuitQuestion {
    pub(super) fn new(root: Owner, natives: Sender<NativeEvent>) -> Rc<Self> {
        Rc::new(Self {
            root,
            natives,
            window: RefCell::default(),
            status: signal(None),
            suppress: signal(false),
        })
    }

    pub(super) fn pending(&self) -> impl Fn() -> bool + 'static + use<> {
        let status = self.status;
        move || status.get_untracked().is_some()
    }

    pub(super) fn ask(self: &Rc<Self>, ask: Ask) {
        match ask {
            Ask::Menu(..) => unreachable!("the root sends menus to the tray proxy"),
            Ask::Question(ticket) => self.open(ticket, Text::QuitQuestion, Some(Text::QuitWorking)),
            Ask::UpdateQuestion(ticket, working) => {
                let working = working.then_some(Text::UpdateWorking);
                self.open(ticket, Text::UpdateQuestion, working);
            }
            Ask::Saving(ticket) => self.set(ticket, Status::Saving),
            Ask::SaveFailed(ticket) => {
                if self.current(ticket).is_some() {
                    self.suppress.set(false);
                    self.set(ticket, Status::SaveFailed);
                }
            }
            Ask::Dismiss(ticket) => self.dismiss(ticket),
            Ask::Declined => cancel_quit_request(),
        }
    }

    /// Opens the question `title` asks, with `working` as its sentence about a task: Quit's, or
    /// Restart to update's, which has its own words, a line about an unsent message every time
    /// and no "Don't show this again".
    fn open(self: &Rc<Self>, ticket: Ticket, title: Text, working: Option<Text>) {
        if self.status.get_untracked().is_some() {
            return;
        }
        self.suppress.set(false);
        self.status.set(Some((ticket, Status::Opening)));
        // As much larger as the text is, so it wraps as it does at 100%. An opening window is kept
        // inside its display, where the body scrolls.
        let scale = font_scale().max(1.0);
        let dialog = window()
            .id(format!("working-quit-{}", ticket.serial()))
            .kind(WindowKind::Dialog)
            .attributes(attributes(title))
            .default_size(size(px(380.0 * scale), px(272.0 * scale)))
            .default_position(WindowPosition::Center);
        let dialog = if let Some(primary) = displays().into_iter().find(|display| display.primary) {
            dialog.display(primary.id)
        } else {
            dialog
        };
        let this = Rc::clone(self);
        let close = Rc::clone(self);
        let Some(window) = open_window(
            dialog
                .on_close_press(move |_| close.answer(ticket, Decision::Cancel))
                .content(move || this.content(ticket, title, working)),
        ) else {
            self.closed(ticket);
            return;
        };
        Os::opened();
        self.window.replace(Some(window));
        let this = Rc::clone(self);
        self.root.run(|| {
            spawn(async move {
                timer(APP_SHOWN_BY).await;
                if this.current(ticket) == Some(Status::Opening) {
                    this.dismiss(ticket);
                }
            })
        });
    }

    fn current(&self, ticket: Ticket) -> Option<Status> {
        self.status
            .get_untracked()
            .filter(|(id, _)| *id == ticket)
            .map(|(_, status)| status)
    }

    fn set(&self, ticket: Ticket, status: Status) {
        if self.current(ticket).is_some() {
            self.status.set(Some((ticket, status)));
        }
    }

    fn answer(&self, ticket: Ticket, decision: Decision) {
        match (self.current(ticket), decision) {
            (Some(Status::Ready | Status::SaveFailed), _)
            | (Some(Status::Opening | Status::Saving), Decision::Cancel) => {
                self.tell(Reply::Answer(ticket, decision));
            }
            _ => {}
        }
    }

    fn dismiss(self: &Rc<Self>, ticket: Ticket) {
        if self
            .current(ticket)
            .is_none_or(|status| status == Status::Closing)
        {
            return;
        }
        self.set(ticket, Status::Closing);
        let Some(window) = self.window.take() else {
            self.unproved(ticket);
            return;
        };
        window.hide();
        let this = Rc::clone(self);
        ask(
            move || Os::quit_hidden(ticket.serial()).then_some(()),
            Some(Instant::now() + ANSWER),
            self.root,
            move |receipt| {
                window.close();
                if receipt == Some(Some(())) {
                    this.closed(ticket);
                } else {
                    let root = this.root;
                    ask(
                        move || Os::quit_hidden(ticket.serial()).then_some(()),
                        Some(Instant::now() + ANSWER),
                        root,
                        move |receipt| {
                            if receipt == Some(Some(())) {
                                this.closed(ticket);
                            } else {
                                this.unproved(ticket);
                            }
                        },
                    );
                }
            },
        );
    }

    fn closed(&self, ticket: Ticket) {
        self.status.set(None);
        self.tell(Reply::QuestionClosed(ticket));
    }

    fn unproved(&self, ticket: Ticket) {
        drop(self.natives.try_send(NativeEvent::Noted(
            "the quit question did not prove it withdrew",
        )));
        self.status.set(None);
        self.tell(Reply::QuestionUnproved(ticket));
    }

    fn tell(&self, reply: Reply) {
        drop(self.natives.try_send(NativeEvent::Tray(reply)));
    }

    /// Readies the shown question and gives Cancel the keyboard once Windows focuses the window.
    fn take_keyboard(self: &Rc<Self>, ticket: Ticket, window: WindowRef, cancel: ElementRef) {
        let this = Rc::clone(self);
        // Windows may refuse the question the foreground; a shown question still answers.
        let (asked, keyboard) = (Rc::new(Cell::new(false)), Cell::new(false));
        effect(move || {
            if keyboard.get() {
                return;
            }
            let Some(state) = window.state().filter(|state| state.visible) else {
                return;
            };
            if this.current(ticket) == Some(Status::Opening) {
                this.set(ticket, Status::Ready);
            }
            if state.focused {
                keyboard.set(true);
                cancel.focus();
            } else {
                this.front(ticket, &asked);
            }
        });
    }

    /// Asks the UI thread, which knows the question's window, to bring `ticket` to the front, unless
    /// an ask is out or one found the question; one that didn't is asked again at the next change.
    fn front(&self, ticket: Ticket, asked: &Rc<Cell<bool>>) {
        if asked.replace(true) {
            return;
        }
        let serial = ticket.serial();
        let asked = Rc::clone(asked);
        ask(
            move || Some(Os::quit_activate(serial)),
            Some(Instant::now() + ANSWER),
            self.root,
            move |found| asked.set(found == Some(Some(true))),
        );
    }

    fn content(
        self: &Rc<Self>,
        ticket: Ticket,
        title: Text,
        working: Option<Text>,
    ) -> impl IntoElement + use<> {
        let strings = catalog();
        let update = title == Text::UpdateQuestion;
        let (cancel_label, answer) = if update {
            (Text::UpdateLater, Text::UpdateRestart)
        } else {
            (Text::QuitCancel, Text::Quit)
        };
        let window = current_window();
        let adopted = window.clone();
        let cancel = element_ref();
        self.take_keyboard(ticket, window, cancel);
        let escape = Rc::clone(self);
        on_key("escape", move |_| escape.answer(ticket, Decision::Cancel));
        let (cancelled, quitting) = (Rc::clone(self), Rc::clone(self));
        let (state, suppress) = (self.status, self.suppress);
        let can_quit = move || matches!(state.get(), Some((id, Status::Ready | Status::SaveFailed)) if id == ticket);
        let suppressing = checkbox()
            .checked(move || suppress.get())
            .disabled(move || state.get() != Some((ticket, Status::Ready)))
            .on_change(move |value: &bool| suppress.set(*value))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .focus_visible(focus_ring)
            .indicator_style(|s| {
                s.size(px(18.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .border_2()
                    .border_color(|| theme().input)
                    .checked(|s| s.bg(|| theme().primary).border_color(|| theme().primary))
            })
            .indicator(
                text(move || if suppress.get() { "✓" } else { "" })
                    .text_color(|| theme().primary_foreground),
            )
            .child(body(strings.get(Text::QuitSuppress)).flex_shrink(1.0));
        question::content(
            strings.with_app(title),
            view()
                .gap(px(14.0))
                .children(working.map(|working| body(strings.get(working))))
                .children(update.then(|| body(strings.get(Text::UpdateUnsent))))
                .children((!update).then_some(suppressing))
                .child(when(
                    move || state.get() == Some((ticket, Status::SaveFailed)),
                    || muted(catalog().get(Text::QuitSaveFailed)),
                )),
            (strings.get(cancel_label), strings.get(answer)),
            move || !can_quit(),
            (cancel, move || cancelled.answer(ticket, Decision::Cancel)),
            move || {
                quitting.answer(
                    ticket,
                    Decision::Quit {
                        suppress: suppress.get_untracked(),
                    },
                );
            },
        )
        .size_full()
        .gap(px(14.0))
        .bg(|| theme().background)
        .child(
            native(QUIT_MARKER)
                .prop(ADOPTED, move || {
                    if adopted.state().is_some() {
                        JsonValue::from(ticket.serial())
                    } else {
                        JsonValue::Null
                    }
                })
                .absolute()
                .w(px(0.0))
                .h(px(0.0)),
        )
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Component, Element, NoEvent, Root, Scope, view};
    use nsh_core::{Core, Points, Size};

    use super::*;

    thread_local! {
        static ASKED: Rc<Cell<bool>> = Rc::default();
    }

    /// A root that asks the question's front twice, as two window changes would.
    struct Fronting;

    impl Component for Fronting {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (natives, _) = async_channel::unbounded();
            let question = QuitQuestion::new(Owner::current(), natives);
            ASKED.with(|asked| {
                question.front(Ticket::new(3), asked);
                question.front(Ticket::new(3), asked);
            });
            view()
        }
    }

    #[test]
    fn the_front_is_asked_of_the_ui_thread_once_at_a_time() {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Size::new(Points(440.0), Points(500.0)),
        );
        core.mount_root(&Root::new::<Fronting>(|| ()));
        core.commit().expect("mounted");
        let tasks = core.take_main_thread_tasks();
        assert_eq!(tasks.len(), 1, "one ask, run where the window is known");
        assert!(ASKED.with(|asked| asked.get()), "held while it is out");
        for task in tasks {
            task.run();
        }
        core.run_component_tasks();
        assert!(
            !ASKED.with(|asked| asked.get()),
            "no question was there, so the next change asks again"
        );
    }

    #[test]
    fn a_question_shown_with_focus_does_not_take_it_back_when_the_user_leaves() {
        use nsh_core::desktop::WindowState;
        use nsh_core::element::Environment;

        struct ShownQuestion;
        impl Component for ShownQuestion {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                let (natives, _) = async_channel::unbounded();
                let question = QuitQuestion::new(Owner::current(), natives);
                let ticket = Ticket::new(3);
                question.status.set(Some((ticket, Status::Opening)));
                let cancel = element_ref();
                question.take_keyboard(ticket, current_window(), cancel);
                view().element_ref(&cancel)
            }
        }

        let environment = |focused| {
            let mut window = WindowState::default();
            window.visible = true;
            window.focused = focused;
            Environment {
                window_state: Some(window),
                ..Environment::default()
            }
        };
        for initially_focused in [true, false] {
            let mut core = Core::new(
                nsh_core::ApproxTextEngine,
                Size::new(Points(380.0), Points(272.0)),
            );
            core.set_environment(environment(initially_focused));
            core.mount_root(&Root::of::<ShownQuestion>());
            core.commit().expect("question shown");
            let claims = core.take_main_thread_tasks();
            assert_eq!(
                claims.len(),
                usize::from(!initially_focused),
                "only a question shown without focus asks for the foreground"
            );
            if !initially_focused {
                for claim in claims {
                    claim.run();
                }
                core.run_component_tasks();
                core.set_environment(environment(true));
                drop(core.commit());
            }

            core.set_environment(environment(false));
            drop(core.commit());
            assert!(
                core.take_main_thread_tasks().is_empty(),
                "leaving a shown question must not queue a foreground claim"
            );
        }
    }
}
