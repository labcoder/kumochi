//! Navigation and mounted content for one typing-panel window life.

use std::rc::Rc;

use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{Focus, Navigation, SettingsTarget};
use kumochi_shell_core::presence::wanted::Tab;
use nsh_core::KeyEvent;
use nsh_core::element::{
    Accessible, ElementRef, IntoElement, ParentElement, Signal, Styled, View, element_ref, on_key,
    px, signal, view,
};
use nsh_core::keymap::Modifiers;

use super::{Panel, typing_view};
use crate::platform::settings_view;
use crate::platform::shell::connections::Host;
use crate::platform::shell::{NativeEvent, SettingsPress, TypingEvent};

/// What the header shows for the window life that made it, reset by every opening.
#[derive(Clone, Copy)]
pub(super) struct Header {
    pub(super) navigation: Signal<Navigation>,
    /// The opening is confirmed in front, so the header may take the keyboard from the field.
    pub(super) admitted: Signal<bool>,
    pub(super) targets: Option<HeaderTargets>,
}

#[derive(Clone, Copy)]
pub(super) struct HeaderTargets {
    tabs: [ElementRef; 3],
    sections: settings_view::SectionRefs,
}

fn body(inactive: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .absolute()
        .size_full()
        .style_with(move |s| if inactive() { s.hidden() } else { s })
        .accessibility_elements_hidden(inactive)
}

impl Panel {
    /// The header over Chat, Tasks and Settings, reset by every opening; only the selected body is
    /// laid out, so Tab, hit testing and a reader find that one, and the hidden field keeps its draft.
    pub(super) fn bodies(
        self: &Rc<Self>,
        life: u64,
        field: ElementRef,
    ) -> impl IntoElement + use<> {
        let (navigation, confirmed) = (signal(Navigation::default()), signal(false));
        let targets = HeaderTargets {
            tabs: std::array::from_fn(|_| element_ref()),
            sections: settings_view::section_refs(),
        };
        if self.window_life.get() == Some(life) {
            self.header.set(Some(Header {
                navigation,
                admitted: confirmed,
                targets: Some(targets),
            }));
        }
        let shortcut = Rc::clone(self);
        on_key("mod+,", move |_| {
            shortcut.navigate(life, |n| n.settings(None));
        });
        let navigator = Rc::clone(self);
        let choose = move |tab, intent| navigator.navigate(life, |n| n.choose(tab, intent));
        let mood = self.mood;
        // The header names no state while Kumo is ready.
        let word = move || {
            mood.map(|m| m.get())
                .filter(|&m| m != Mood::Ready)
                .map(Mood::word)
        };
        let inactive = move |tab| navigation.get().tab() != tab;
        let changed = Rc::clone(self);
        let focused = Rc::clone(self);
        let escaped = Rc::clone(self);
        let shared_settings = self.settings;
        let settings = shared_settings.map(|settings| {
            let select = Rc::clone(self);
            let save = Rc::clone(self);
            let delete = Rc::clone(self);
            let connect = Rc::clone(self);
            body(move || inactive(Tab::Settings))
                .p(px(16.0))
                .child(settings_view::content(
                    settings,
                    move || navigation.get().section(),
                    (136.0, targets.sections),
                    move |section| {
                        select
                            .navigate(life, |n| n.settings(Some(SettingsTarget::Section(section))));
                    },
                    move |generation, press| {
                        save.settings_pressed(
                            life,
                            match press {
                                settings_view::PreferencePress::Appearance(change) => {
                                    SettingsPress::Appearance { generation, change }
                                }
                                settings_view::PreferencePress::Voice(press) => {
                                    SettingsPress::Voice { generation, press }
                                }
                            },
                        );
                    },
                    move || delete.settings_pressed(life, SettingsPress::OpenPrivacy),
                    (
                        move || confirmed.get() && !inactive(Tab::Settings),
                        move |input| {
                            if connect.admitted_header(life).is_some()
                                && let Some(opening) = connect.opening.get()
                            {
                                connect
                                    .natives
                                    .try_send(NativeEvent::Connections(Host::Panel(opening), input))
                                    .ok();
                            }
                        },
                    ),
                ))
        });
        view()
            .size_full()
            .flex_col()
            .child(typing_view::header(
                navigation,
                confirmed,
                targets.tabs,
                word,
                move || {
                    shared_settings
                        .is_some_and(|settings| settings.connections.with(|p| p.needs_you))
                },
                choose,
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .relative()
                    .child(body(move || inactive(Tab::Chat)).child(typing_view::field(
                        field,
                        self.draft.borrow().clone(),
                        move |text| changed.edited(life, text),
                        move || focused.field_focused(life),
                        move || escaped.escape(life),
                    )))
                    .child(body(move || inactive(Tab::Tasks)).child(typing_view::tasks()))
                    .children(settings),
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

    fn admitted_header(&self, life: u64) -> Option<Header> {
        self.header
            .get()
            .filter(|h| self.window_life.get() == Some(life) && h.admitted.get_untracked())
    }

    fn settings_pressed(&self, life: u64, press: SettingsPress) {
        if self
            .admitted_header(life)
            .is_some_and(|h| h.navigation.get_untracked().tab() == Tab::Settings)
            && let Some(opening) = self.opening.get()
        {
            self.tell(TypingEvent::Settings(opening, press));
        }
    }

    /// Moves the header for the window life that made it, once the opening is confirmed in front,
    /// and puts the keyboard where the move says.
    pub(super) fn navigate(&self, life: u64, change: impl FnOnce(&mut Navigation) -> Focus) {
        let Some(header) = self.admitted_header(life) else {
            return;
        };
        let mut navigation = header.navigation.get_untracked();
        let focus = change(&mut navigation);
        header.navigation.set(navigation);
        match focus {
            Focus::Composer => self.field.get().iter().for_each(ElementRef::focus),
            Focus::Tabs => {
                if let Some(targets) = header.targets {
                    typing_view::focus_tab(targets.tabs, navigation.tab());
                }
            }
            Focus::Section(section) => {
                if let Some(targets) = header.targets {
                    settings_view::focus_section(targets.sections, section);
                }
            }
        }
    }
}
