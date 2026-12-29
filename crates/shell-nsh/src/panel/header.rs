//! The docked panel's adapter for the shared view.

use std::rc::Rc;

use kumochi_shell_core::custody::SlotKey;
use kumochi_shell_core::presence::navigation::{Intent, Navigation};
use kumochi_shell_core::presence::wanted::{Landing, Tab};
use nsh_core::KeyEvent;
use nsh_core::element::{ElementRef, IntoElement, effect, untracked};
use nsh_core::keymap::Modifiers;

use super::Panel;
use crate::platform::box_editor::BoxEditor;
use crate::platform::shell::connections::{Host, Input};
use crate::platform::shell::{NativeEvent, TypingEvent, WindowEvent, chat};
use crate::platform::surface_view::{Mount, ViewPress};

impl Panel {
    fn landing(&self) -> Tab {
        self.landing.get().map_or(Tab::Chat, Landing::tab)
    }

    fn landing_navigation(&self) -> Navigation {
        let mut navigation = Navigation::default();
        navigation.choose(self.landing(), Intent::Roved);
        navigation
    }

    pub(super) fn reset_composer(&self) {
        if let Some(editor) = self.editor.get() {
            editor.dock_opening((self.landing() == Tab::Chat).then_some(SlotKey::Kumo));
        }
        if let Some(header) = self.header.get() {
            header.admitted.set(false);
            header.navigation.set(self.landing_navigation());
        }
    }

    pub(super) fn early_composer(&self) -> Option<nsh_core::NodeId> {
        let editor = self.editor.get()?;
        if self.landing() == Tab::Chat && untracked(|| editor.dock_hears(SlotKey::Kumo)) {
            self.field.get()?.node()
        } else {
            None
        }
    }

    pub(super) fn bodies(
        self: &Rc<Self>,
        life: u64,
        field: ElementRef,
    ) -> impl IntoElement + use<> {
        let mut header = super::Header::mounted(self.landing_navigation(), None);
        let editor = BoxEditor::new(self.view.editors());
        let state = self.view;
        let (availability, tabs) = (self.dismiss_available, header);
        let targets = header.targets.as_mut().expect("a mounted header");
        targets.end = targets
            .end
            .with_dismissal(move || availability.get() && tabs.converses(state.tasks()));
        let end = targets.end;
        editor.dock_opening((self.landing() == Tab::Chat).then_some(SlotKey::Kumo));
        effect(move || {
            if header.admitted.get() {
                editor.dock_admitted(state.dock_slot(header.navigation.get().tab()));
            }
        });
        if self.window_life.get() == Some(life) {
            self.header.set(Some(header));
            self.editor.set(Some(editor));
        }
        let chat = self.view.chat.map(|conversation| {
            let panel = Rc::clone(self);
            let host = move || {
                if panel.window_life.get() != Some(life)
                    || !panel.view.owns(panel.draft_writer.get())
                {
                    return None;
                }
                panel.opening.get().map(chat::Host::Panel)
            };
            header.tell_tab(host.clone(), self.natives.clone());
            header.chat_mount(
                conversation,
                self.view.tasks(),
                host,
                self.natives.clone(),
                self.view.presses(),
            )
        });
        let (pressed, focused, escaped) = (Rc::clone(self), Rc::clone(self), Rc::clone(self));
        Mount {
            header,
            field,
            editor,
            state,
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
