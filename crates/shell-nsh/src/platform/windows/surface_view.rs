//! Mounted presence content: navigation, focus targets, and shared Settings sections.

use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{Focus, Navigation, SettingsTarget};
use kumochi_shell_core::presence::wanted::Tab;
use nsh_core::element::{
    Accessible, ElementRef, IntoElement, ParentElement, Signal, Styled, View, element_ref, on_key,
    px, signal, view,
};

use super::typing_view;
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::{SettingsPress, connections};

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub(super) navigation: Signal<Navigation>,
    pub(super) admitted: Signal<bool>,
    pub(super) targets: Option<HeaderTargets>,
}

#[derive(Clone, Copy)]
pub(super) struct HeaderTargets {
    tabs: [ElementRef; 3],
    sections: settings_view::SectionRefs,
}

impl Header {
    pub(super) fn mounted(navigation: Navigation) -> Self {
        Self {
            navigation: signal(navigation),
            admitted: signal(false),
            targets: Some(HeaderTargets {
                tabs: std::array::from_fn(|_| element_ref()),
                sections: settings_view::section_refs(),
            }),
        }
    }

    pub(super) fn navigate(
        self,
        field: Option<ElementRef>,
        change: impl FnOnce(&mut Navigation) -> Focus,
    ) {
        if !self.admitted.get_untracked() {
            return;
        }
        let mut navigation = self.navigation.get_untracked();
        let focus = change(&mut navigation);
        self.navigation.set(navigation);
        match focus {
            Focus::Composer => field.iter().for_each(ElementRef::focus),
            Focus::Tabs => {
                if let Some(targets) = self.targets {
                    typing_view::focus_tab(targets.tabs, navigation.tab());
                }
            }
            Focus::Section(section) => {
                if let Some(targets) = self.targets {
                    settings_view::focus_section(targets.sections, section);
                }
            }
        }
    }
}

pub(super) enum ViewPress {
    Settings(SettingsPress),
    Connections(connections::Input),
}

pub(super) struct Mount {
    pub(super) header: Header,
    pub(super) field: ElementRef,
    pub(super) draft: String,
    pub(super) mood: Option<Signal<Mood>>,
    pub(super) settings: Option<Settings>,
}

fn body(inactive: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .absolute()
        .size_full()
        .style_with(move |s| if inactive() { s.hidden() } else { s })
        .accessibility_elements_hidden(inactive)
}

impl Mount {
    pub(super) fn bodies(
        self,
        press: impl Fn(ViewPress) + Clone + 'static,
        edited: impl Fn(&str) + 'static,
        focused: impl Fn() + 'static,
        dismiss: impl Fn() + 'static,
    ) -> impl IntoElement {
        let Self {
            header,
            field,
            draft,
            mood,
            settings,
        } = self;
        let Header {
            navigation,
            admitted,
            targets,
        } = header;
        let targets = targets.expect("a mounted header has its focus targets");
        on_key("mod+,", move |_| {
            header.navigate(Some(field), |n| n.settings(None));
        });
        let choose = move |tab, intent| header.navigate(Some(field), |n| n.choose(tab, intent));
        let word = move || {
            mood.map(|m| m.get())
                .filter(|&m| m != Mood::Ready)
                .map(Mood::word)
        };
        let inactive = move |tab| navigation.get().tab() != tab;
        let settings_panel = settings.map(|settings| {
            let (save, delete, connect) = (press.clone(), press.clone(), press);
            let accepts = move || admitted.get() && !inactive(Tab::Settings);
            body(move || inactive(Tab::Settings))
                .p(px(16.0))
                .child(settings_view::content(
                    settings,
                    move || navigation.get().section(),
                    (136.0, targets.sections),
                    move |section| {
                        header.navigate(Some(field), |n| {
                            n.settings(Some(SettingsTarget::Section(section)))
                        });
                    },
                    move |generation, press| {
                        if accepts() {
                            save(ViewPress::Settings(match press {
                                settings_view::PreferencePress::Appearance(change) => {
                                    SettingsPress::Appearance { generation, change }
                                }
                                settings_view::PreferencePress::Voice(press) => {
                                    SettingsPress::Voice { generation, press }
                                }
                            }));
                        }
                    },
                    move || {
                        if accepts() {
                            delete(ViewPress::Settings(SettingsPress::OpenPrivacy));
                        }
                    },
                    (accepts, move |input| connect(ViewPress::Connections(input))),
                ))
        });
        view()
            .size_full()
            .flex_col()
            .child(typing_view::header(
                navigation,
                admitted,
                targets.tabs,
                word,
                move || settings.is_some_and(|s| s.connections.with(|p| p.needs_you)),
                choose,
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .relative()
                    .child(
                        body(move || inactive(Tab::Chat))
                            .child(typing_view::field(field, draft, edited, focused, dismiss)),
                    )
                    .child(body(move || inactive(Tab::Tasks)).child(typing_view::tasks()))
                    .children(settings_panel),
            )
    }
}
