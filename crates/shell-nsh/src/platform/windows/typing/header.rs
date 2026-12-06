//! The docked panel's adapter for the shared view.

use std::rc::Rc;

#[cfg(test)]
use kumochi_shell_core::presence::navigation::Focus;
use kumochi_shell_core::presence::navigation::Navigation;
use nsh_core::KeyEvent;
use nsh_core::element::{ElementRef, IntoElement};
use nsh_core::keymap::Modifiers;

use super::Panel;
use crate::platform::shell::connections::Host;
use crate::platform::shell::{NativeEvent, TypingEvent, WindowEvent};
use crate::platform::windows::surface_view::{Mount, ViewPress};

impl Panel {
    pub(super) fn bodies(
        self: &Rc<Self>,
        life: u64,
        field: ElementRef,
    ) -> impl IntoElement + use<> {
        let header = super::Header::mounted(Navigation::default());
        if self.window_life.get() == Some(life) {
            self.header.set(Some(header));
        }
        let (pressed, focused, escaped) = (Rc::clone(self), Rc::clone(self), Rc::clone(self));
        let edited = Rc::clone(self);
        Mount {
            header,
            field,
            state: self.view,
            mood: self.mood,
            settings: self.settings,
            window: None,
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
                        ViewPress::Connections(input) => drop(
                            pressed
                                .natives
                                .try_send(NativeEvent::Connections(Host::Panel(opening), input)),
                        ),
                    }
                }
            },
            move |text| edited.edited(life, text),
            move || focused.field_focused(life),
            move || escaped.escape(life),
        )
    }

    pub(super) fn control_escape(&self, life: u64, key: &KeyEvent) {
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

    #[cfg(test)]
    pub(super) fn navigate(&self, life: u64, change: impl FnOnce(&mut Navigation) -> Focus) {
        if let Some(header) = self.admitted_header(life) {
            header.navigate(self.field.get(), self.view, change);
        }
    }
}
