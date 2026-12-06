//! The same content and focus targets mounted in the panel and in the normal window.

use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{Focus, Intent, Navigation, SettingsTarget};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::element::desktop::WindowRef;
use nsh_core::element::{
    Accessible, ElementRef, Interactive, IntoElement, ParentElement, Signal, Styled, View,
    element_ref, on_key, px, signal, view, when,
};

use super::typing_view;
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::{SettingsPress, connections};

#[derive(Clone, Copy)]
pub(super) struct ViewState {
    navigation: Signal<Navigation>,
    pub(super) draft: Signal<String>,
    writer: Signal<Writer>,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Writer {
    stamp: u64,
    edited: bool,
}

impl ViewState {
    pub(super) fn new() -> Self {
        Self {
            navigation: signal(Navigation::default()),
            draft: signal(String::new()),
            writer: signal(Writer::default()),
        }
    }

    pub(super) fn selected(self, tab: Tab) -> Navigation {
        let mut navigation = self.navigation.get_untracked();
        navigation.choose(tab, Intent::Roved);
        navigation
    }

    pub(super) fn claim(self) -> u64 {
        let stamp = self.writer.get_untracked().stamp.wrapping_add(1);
        self.writer.set(Writer {
            stamp,
            edited: false,
        });
        stamp
    }

    pub(super) fn edit(self, stamp: u64, text: &str) {
        let writer = self.writer.get_untracked();
        let current = writer.stamp == stamp;
        if (current || !writer.edited && writer.stamp == stamp.wrapping_add(1))
            && self.draft.with_untracked(|draft| draft != text)
        {
            if current && !writer.edited {
                self.writer.set(Writer {
                    edited: true,
                    ..writer
                });
            }
            self.draft.set(text.to_owned());
        }
    }
}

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
        state: ViewState,
        change: impl FnOnce(&mut Navigation) -> Focus,
    ) {
        if !self.admitted.get_untracked() {
            return;
        }
        let mut navigation = self.navigation.get_untracked();
        let focus = change(&mut navigation);
        state.navigation.set(navigation);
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
    Move(Tab),
    Settings(SettingsPress),
    Connections(connections::Input),
}

pub(super) struct Mount {
    pub(super) header: Header,
    pub(super) field: ElementRef,
    pub(super) state: ViewState,
    pub(super) mood: Option<Signal<Mood>>,
    pub(super) settings: Option<Settings>,
    pub(super) window: Option<WindowRef>,
}

fn body(inactive: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .absolute()
        .size_full()
        .style_with(move |s| if inactive() { s.hidden() } else { s })
        .accessibility_elements_hidden(inactive)
}

#[derive(Clone, Copy)]
enum HostKind {
    Panel,
    Window,
}

fn host_controls(
    host: HostKind,
    header: Header,
    state: ViewState,
    press: impl Fn(ViewPress) + 'static,
) -> (impl IntoElement, impl IntoElement) {
    let floating = matches!(host, HostKind::Window);
    let Header {
        navigation,
        admitted,
        ..
    } = header;
    let action = settings_view::action_button(
        Strings::english().get(if floating {
            Text::BackToDock
        } else {
            Text::OpenAsWindow
        }),
        settings_view::Kind::Plain,
        move || !admitted.get(),
    )
    .on_press(move || {
        if admitted.get_untracked() {
            let navigation = navigation.get_untracked();
            state.navigation.set(navigation);
            press(ViewPress::Move(navigation.tab()));
        }
    });
    (
        view().size(px(40.0)).child(when(
            move || floating && admitted.get(),
            crate::ui::kumo::view::header_face,
        )),
        view()
            .flex_1()
            .h_full()
            .flex_row()
            .items_center()
            .child(view().flex_1().h_full().window_drag(floating))
            .child(action),
    )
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
            state,
            mood,
            settings,
            window,
        } = self;
        let Header {
            navigation,
            admitted,
            targets,
        } = header;
        let targets = targets.expect("a mounted header has its focus targets");
        on_key("mod+,", move |_| {
            header.navigate(Some(field), state, |n| n.settings(None));
        });
        let choose =
            move |tab, intent| header.navigate(Some(field), state, |n| n.choose(tab, intent));
        let word = move || {
            mood.map(|m| m.get())
                .filter(|&m| m != Mood::Ready)
                .map(Mood::word)
        };
        let inactive = move |tab| navigation.get().tab() != tab;
        let host = if window.is_some() {
            HostKind::Window
        } else {
            HostKind::Panel
        };
        let wide = nsh_core::element::computed(move || {
            window
                .as_ref()
                .and_then(WindowRef::state)
                .is_some_and(|s| s.content_bounds.size.width >= px(720.0))
        });
        let move_host = press.clone();
        let settings_panel = settings.map(|settings| {
            let (save, delete, connect) = (press.clone(), press.clone(), press);
            let accepts = move || admitted.get() && !inactive(Tab::Settings);
            body(move || inactive(Tab::Settings))
                .p(px(16.0))
                .child(settings_view::content(
                    settings,
                    move || navigation.get().section(),
                    (
                        move || if wide.get() { px(190.0) } else { px(136.0) },
                        targets.sections,
                    ),
                    move |section| {
                        header.navigate(Some(field), state, |n| {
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
                host_controls(host, header, state, move_host),
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .relative()
                    .child(body(move || inactive(Tab::Chat)).child(typing_view::field(
                        field,
                        (state.draft, admitted),
                        move || wide.get(),
                        edited,
                        focused,
                        dismiss,
                    )))
                    .child(body(move || inactive(Tab::Tasks)).child(typing_view::tasks()))
                    .children(settings_panel),
            )
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::navigation::Section;
    use nsh_core::element::{Component, NoEvent, Root, Runtime, Scope, size};
    use nsh_core::{Core, EventKind, EventPayload, MountItem};
    use nsh_platform_windows::DWriteTextEngine;

    use super::*;

    #[test]
    fn a_settings_section_follows_the_selected_tab_to_each_host() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let state = ViewState::new();
        let admitted = |navigation| Header {
            navigation: signal(navigation),
            admitted: signal(true),
            targets: None,
        };
        admitted(Navigation::default()).navigate(None, state, |n| {
            n.settings(Some(SettingsTarget::Section(Section::Privacy)))
        });
        let window = state.selected(Tab::Settings);
        assert_eq!(window.tab(), Tab::Settings);
        assert_eq!(window.section(), Section::Privacy);
        admitted(window).navigate(None, state, |n| {
            n.settings(Some(SettingsTarget::Section(Section::Connections)))
        });
        let panel = state.selected(Tab::Settings);
        assert_eq!(panel.tab(), Tab::Settings);
        assert_eq!(panel.section(), Section::Connections);
    }

    struct TwoMounts;

    impl Component for TwoMounts {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let state = ViewState::new();
            view().children([(), ()].map(|()| {
                typing_view::field(
                    element_ref(),
                    (state.draft, signal(true)),
                    || false,
                    move |text| state.edit(0, text),
                    || {},
                    || {},
                )
            }))
        }
    }

    #[test]
    fn each_mounted_composer_observes_the_others_edits_and_clear() {
        let mut core = Core::new(DWriteTextEngine::default(), size(px(520.0), px(600.0)));
        core.mount_root(&Root::new::<TwoMounts>(|| ()));
        let [panel, window]: [_; 2] = core
            .commit()
            .expect("both fields mounted")
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>()
            .try_into()
            .expect("two mounted fields");
        for (source, destination, draft, count) in [
            (panel, window, "dock draft", 1),
            (window, panel, "window draft", 2),
            (panel, window, "", 3),
        ] {
            core.input_changed(source, draft, count);
            assert!(core.component_event(
                source,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: draft.into(),
                    count,
                }
            ));
            let batch = core
                .commit()
                .expect("the other host's controlled value changed");
            assert!(batch.items.iter().any(|item| matches!(
                item, MountItem::InputValue { id, text, .. } if *id == destination && text == draft
            )), "destination did not receive {draft:?}");
        }
    }
}
