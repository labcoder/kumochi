//! The docked panel's adapter for the shared view.

use std::rc::Rc;

use kumochi_shell_core::presence::navigation::Navigation;
use nsh_core::KeyEvent;
use nsh_core::element::{ElementRef, IntoElement};
use nsh_core::keymap::Modifiers;

use super::Panel;
use crate::platform::shell::connections::{Host, Input};
use crate::platform::shell::{NativeEvent, TypingEvent, WindowEvent, chat};
use crate::platform::surface_view::{Mount, ViewPress};

impl Panel {
    pub(super) fn bodies(
        self: &Rc<Self>,
        life: u64,
        field: ElementRef,
    ) -> impl IntoElement + use<> {
        let header = super::Header::mounted(Navigation::default(), None);
        if self.window_life.get() == Some(life) {
            self.header.set(Some(header));
        }
        let end = header.targets.expect("a mounted header").end;
        let chat = self.view.chat.map(|conversation| {
            let panel = Rc::clone(self);
            header.chat_mount(
                conversation,
                self.view.tasks(),
                move || {
                    if panel.window_life.get() != Some(life)
                        || !panel.view.owns(panel.draft_writer.get())
                    {
                        return None;
                    }
                    panel.opening.get().map(chat::Host::Panel)
                },
                self.natives.clone(),
                self.view.fence(),
            )
        });
        let (pressed, focused, escaped) = (Rc::clone(self), Rc::clone(self), Rc::clone(self));
        Mount {
            header,
            field,
            state: self.view,
            mood: self.mood,
            settings: self.settings,
            window: None,
            dismiss_one: Some(self.dismiss_one(life, header, end)),
            kumo: None,
            chat,
        }
        .bodies(
            move |press| {
                if pressed.admitted_header(life).is_none() {
                    return;
                }
                if let Some(opening) = pressed.opening.get() {
                    match press {
                        ViewPress::Move(tab) => drop(
                            pressed
                                .natives
                                .try_send(NativeEvent::Window(WindowEvent::Open(opening, tab))),
                        ),
                        ViewPress::Settings(press) => {
                            pressed.tell(TypingEvent::Settings(opening, press));
                        }
                        ViewPress::Connections(input) => {
                            if let Input::Enter(visit) = &input
                                && let Some(old) = pressed.connections.replace(Some(visit.clone()))
                                && old != *visit
                            {
                                old.retire();
                            }
                            drop(
                                pressed.natives.try_send(NativeEvent::Connections(
                                    Host::Panel(opening),
                                    input,
                                )),
                            );
                        }
                    }
                }
            },
            move || focused.field_focused(life),
            move || escaped.escape(life),
        )
    }

    pub(super) fn control_escape(self: &Rc<Self>, life: u64, key: &KeyEvent) {
        if &*key.key == "Escape"
            && !key.repeat
            && !key.default_prevented
            && key.modifiers == Modifiers::default()
        {
            self.escape(life);
        }
    }

    fn admitted_header(&self, life: u64) -> Option<super::Header> {
        self.header
            .get()
            .filter(|h| self.window_life.get() == Some(life) && h.admitted.get_untracked())
    }
}
