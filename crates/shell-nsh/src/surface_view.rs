//! The same content and focus targets mounted in the panel and in the normal window.

use std::cell::RefCell;
use std::rc::Rc;

use async_channel::Sender;
use kumochi_protocol::message::ThreadId;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{Focus, Intent, Navigation, SettingsTarget};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::element::desktop::WindowRef;
use nsh_core::element::{
    Accessible, ElementRef, Interactive, IntoElement, Memo, ParentElement, Signal, Styled, View,
    cleanup, computed, effect, element_ref, on_key, px, signal, view, when,
};

use super::tasks_view::{self, TasksState};
use super::typing_view;
use crate::platform::chat_view::{self, Conversation};
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::chat::compose::{Composer, Told};
use crate::platform::shell::chat::tasks::{Cards, Opened};
use crate::platform::shell::{NativeEvent, SettingsPress, chat, connections};
use crate::ui::button::{Kind, compact};
use kumochi_shell_core::presence::typing;

#[derive(Clone, Copy)]
pub(super) struct ViewState {
    navigation: Signal<Navigation>,
    pub(super) draft: Signal<String>,
    writer: Signal<Writer>,
    pub(super) chat: Option<Conversation>,
    composer: Signal<Composer>,
    refusal: Signal<Option<Text>>,
    /// Words the box sends again once the pair opens, while it still holds exactly them.
    replay: Signal<Option<String>>,
    tasks: TasksState,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Writer {
    stamp: u64,
    edited: bool,
}

impl ViewState {
    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::make(None)
    }

    pub(super) fn with_chat(chat: Conversation) -> Self {
        Self::make(Some(chat))
    }

    fn make(chat: Option<Conversation>) -> Self {
        let state = Self {
            navigation: signal(Navigation::default()),
            draft: signal(String::new()),
            writer: signal(Writer::default()),
            chat,
            composer: signal(Composer::default()),
            refusal: signal(None),
            replay: signal(None),
            tasks: TasksState::new(),
        };
        keep_drafts(state.navigation, state.tasks.cards, state.draft);
        state
    }

    /// The Tasks tab's state, which both hosts share.
    pub(super) fn tasks(self) -> TasksState {
        self.tasks
    }

    pub(super) fn show_tasks(self, cards: chat::tasks::Cards) {
        self.tasks.cards.set(cards);
    }

    pub(super) fn answered(self, thread: kumochi_protocol::message::ThreadId, told: Told) {
        self.tasks.answered(thread, told);
    }

    fn box_state(self, admitted: Signal<bool>) -> typing_view::BoxState {
        let (navigation, cards) = (self.navigation, self.tasks.cards);
        let strings = Strings::english();
        typing_view::BoxState {
            draft: self.draft,
            admitted,
            composer: self.composer,
            refusal: self.refusal,
            replay: self.replay,
            hint: computed(move || {
                cards.with(
                    |c| match (addressed(navigation.get().tab(), &c.open), &c.open) {
                        (Some(Target::Task(_)), Opened::Task { title, .. })
                            if !title.is_empty() =>
                        {
                            strings.with_task(Text::MessageHintTask, title)
                        }
                        // A task just named has no title until Browse lists it.
                        (Some(Target::Task(_) | Target::New), _) => {
                            strings.get(Text::MessageHintNew)
                        }
                        _ => strings.get(Text::MessageHint),
                    },
                )
            }),
        }
    }

    pub(super) fn composer(self, composer: Composer) {
        self.composer.set(composer);
    }

    /// The pump's answer to a send, or words it gives back, kept by [`typing::settle`] and
    /// [`typing::restore`].
    pub(super) fn told(self, told: Told) {
        match told {
            Told::Answered { sent, submission } => {
                let mut draft = self.draft.get_untracked();
                typing::settle(&mut draft, &sent, submission);
                if self.draft.with_untracked(|old| *old != draft) {
                    self.draft.set(draft);
                }
                let mut refusal = self.refusal.get_untracked();
                submission.update_notice(&mut None::<()>, &mut refusal);
                self.refusal.set(refusal);
            }
            Told::Ready(sent) => {
                if self.draft.with_untracked(|draft| *draft == sent) {
                    self.replay.set(Some(sent));
                }
            }
            Told::Restore(words) => {
                if let Some(words) = typing::restore(&self.draft.get_untracked(), words) {
                    self.draft.set(words.as_str().to_owned());
                }
            }
        }
    }

    pub(super) fn selected(self, tab: Tab) -> Navigation {
        let mut navigation = self.navigation.get_untracked();
        navigation.choose(tab, Intent::Roved);
        self.navigation.set(navigation);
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

    pub(super) fn owns(self, stamp: u64) -> bool {
        self.writer.with(|writer| writer.stamp == stamp)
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
            if self.refusal.with_untracked(Option::is_some) {
                self.refusal.set(None);
            }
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
    pub(super) chat: Option<ChatMount>,
}

pub(super) struct ChatMount {
    conversation: Conversation,
    visit: Signal<Option<chat::Visit>>,
    tasks: Signal<Option<chat::Visit>>,
    natives: Sender<NativeEvent>,
    /// The conversation shows: on Chat, or on Tasks with a task or a new one open.
    converses: Memo<bool>,
    /// A new task's conversation, which shows what it's for until it has one.
    fresh: Memo<bool>,
    /// The conversation reads what the box addresses.
    caught_up: Memo<bool>,
}

impl ChatMount {
    /// Sends a tab's asks for the visit this host shows now (the Chat tab's for the box, the
    /// Tasks tab's for its overview); a host without that tab sends none.
    fn route<T: 'static>(
        mount: Option<&Self>,
        visit: fn(&Self) -> Signal<Option<chat::Visit>>,
        event: fn(chat::Visit, T) -> NativeEvent,
    ) -> impl Fn(T) + Clone + 'static {
        let route = mount.map(|m| (visit(m), m.natives.clone()));
        move |input| {
            if let Some((visit, natives)) = &route
                && let Some(visit) = visit.get_untracked()
            {
                drop(natives.try_send(event(visit, input)));
            }
        }
    }

    fn content(self, header: Header) -> impl IntoElement {
        let Self {
            conversation,
            visit,
            natives,
            converses,
            fresh,
            caught_up,
            ..
        } = self;
        let active = move || {
            header.admitted.get()
                && converses.get()
                && !fresh.get()
                && caught_up.get()
                && visit.with(Option::is_some)
        };
        view()
            .size_full()
            .style_with(move |s| if active() { s } else { s.hidden() })
            .accessibility_elements_hidden(move || !active())
            .child(chat_view::content(
                conversation,
                active,
                visit,
                move |visit, input| {
                    drop(natives.try_send(NativeEvent::Chat(visit, input)));
                },
            ))
    }
}

impl Header {
    pub(super) fn chat_mount(
        self,
        conversation: Conversation,
        tasks: TasksState,
        host: impl Fn() -> Option<chat::Host> + 'static,
        natives: Sender<NativeEvent>,
    ) -> ChatMount {
        let navigation = self.navigation;
        let converses = computed(move || {
            tasks
                .cards
                .with(|c| addressed(navigation.get().tab(), &c.open).is_some())
        });
        let fresh = computed(move || {
            tasks
                .cards
                .with(|c| addressed(navigation.get().tab(), &c.open))
                == Some(Target::New)
        });
        let caught_up = computed(move || {
            let reads = conversation.thread();
            tasks
                .cards
                .with(|c| caught_up(addressed(navigation.get().tab(), &c.open), &c.open, reads))
        });
        let listing = computed(move || navigation.get().tab() == Tab::Tasks);
        // Read on each admission, never memoized: a host's cells change with no signal.
        let host = Rc::new(host);
        let on = move |shows: Memo<bool>| {
            let host = Rc::clone(&host);
            move || (self.admitted.get() && shows.get()).then(|| host())?
        };
        let search = tasks.search;
        let visit = visits(on(converses), natives.clone(), |visit, entered| {
            NativeEvent::Chat(
                visit,
                if entered {
                    chat::Input::Enter
                } else {
                    chat::Input::Leave
                },
            )
        });
        let tasks = visits(on(listing), natives.clone(), move |visit, entered| {
            let input = if entered {
                // A commit made while no visit was current reaches the pump with the visit.
                chat::TasksInput::Enter(search.get_untracked())
            } else {
                chat::TasksInput::Leave
            };
            NativeEvent::Tasks(visit, input)
        });
        ChatMount {
            conversation,
            visit,
            tasks,
            natives,
            converses,
            fresh,
            caught_up,
        }
    }
}

/// What the box addresses on the tab: Kumo on Chat, and on Tasks a new task or the open one;
/// none where it doesn't show.
fn addressed(tab: Tab, open: &Opened) -> Option<Target> {
    match (tab, open) {
        (Tab::Chat, _) => Some(Target::Kumo),
        (Tab::Tasks, Opened::New) => Some(Target::New),
        (Tab::Tasks, Opened::Task { id, .. }) => Some(Target::Task(*id)),
        _ => None,
    }
}

/// Whether the conversation reads what the box addresses: the pump's page follows a tab switch a
/// turn later, showing the other thread's rows until then. Offline it reads nothing.
fn caught_up(to: Option<Target>, open: &Opened, reads: Option<ThreadId>) -> bool {
    let Some(reads) = reads else {
        return true;
    };
    match to {
        Some(Target::Task(id)) => reads == id,
        Some(Target::Kumo) => open.task() != Some(reads),
        Some(Target::New) => false,
        None => true,
    }
}

/// Keeps the box's words with what it addresses (M4): each target's words are parked while
/// another shows, so words typed to Kumo never reach a task. A new task the pump names, or refuses
/// back to New, keeps its words.
// shortcut: words sent and switched away from before the pump answers are parked as they read,
// and the answer settles the box now shown, so they come back on return; key answers by target
// if that is seen.
fn keep_drafts(navigation: Signal<Navigation>, cards: Signal<Cards>, draft: Signal<String>) {
    let held = RefCell::new((Some(Target::Kumo), Vec::<(Target, String)>::new()));
    effect(move || {
        let (to, named) = cards.with(|c| (addressed(navigation.get().tab(), &c.open), c.named));
        let mut held = held.borrow_mut();
        let (from, parked) = &mut *held;
        if *from == to {
            return;
        }
        let named = named
            && matches!(
                (*from, to),
                (Some(Target::New), Some(Target::Task(_)))
                    | (Some(Target::Task(_)), Some(Target::New))
            );
        if !named {
            if let Some(from) = *from {
                parked.retain(|(key, _)| *key != from);
                let words = draft.get_untracked();
                if !words.is_empty() {
                    parked.push((from, words));
                }
            }
            if let Some(to) = to {
                let at = parked.iter().position(|(key, _)| *key == to);
                draft.set(at.map_or_else(String::new, |at| parked.swap_remove(at).1));
            }
        }
        *from = to;
    });
}

/// A new visit each time `host` shows a tab, told to the pump as it enters and as it leaves.
fn visits(
    host: impl Fn() -> Option<chat::Host> + 'static,
    natives: Sender<NativeEvent>,
    tell: impl Fn(chat::Visit, bool) -> NativeEvent + Copy + 'static,
) -> Signal<Option<chat::Visit>> {
    let visit = signal(None::<chat::Visit>);
    let host = computed(host);
    effect(move || {
        let next = host.get().map(chat::Visit::new);
        if let Some(entered) = &next {
            drop(natives.try_send(tell(entered.clone(), true)));
            let (visit, natives) = (entered.clone(), natives.clone());
            cleanup(move || drop(natives.try_send(tell(visit, false))));
        }
        visit.set(next);
    });
    visit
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
    let action = compact(
        Strings::english().get(if floating {
            Text::BackToDock
        } else {
            Text::OpenAsWindow
        }),
        Kind::Secondary,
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
    #[expect(
        clippy::too_many_lines,
        reason = "the header and one body per tab, mounted together"
    )]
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
            chat,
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
        let inactive = move |tab| navigation.get().tab() != tab;
        let cards = state.tasks.cards;
        let shown = move || cards.with(|c| addressed(navigation.get().tab(), &c.open));
        let task_open = move || !inactive(Tab::Tasks) && shown().is_some();
        let named = Rc::new(Strings::english());
        let word = move || {
            let word = mood
                .map(|m| m.get())
                .filter(|&m| m != Mood::Ready)
                .map(Mood::word)?;
            let task = cards.with(|c| match &c.open {
                Opened::Task { title, .. } if task_open() && !title.is_empty() => {
                    Some(title.clone())
                }
                _ => None,
            });
            Some(task.map_or_else(
                || named.get(word),
                |task| named.state_with_task(word, &task),
            ))
        };
        let host = if window.is_some() {
            HostKind::Window
        } else {
            HostKind::Panel
        };
        let wide = computed(move || {
            window
                .as_ref()
                .and_then(WindowRef::state)
                .is_some_and(|s| s.content_bounds.size.width >= px(720.0))
        });
        let (move_host, mount) = (press.clone(), chat.as_ref());
        let compose = ChatMount::route(mount, |m| m.visit, NativeEvent::Compose);
        let overview = ChatMount::route(mount, |m| m.tasks, NativeEvent::Tasks);
        let (heading, fresh) = (overview.clone(), chat.as_ref().map(|m| m.fresh));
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
                            save(preference(generation, press));
                        }
                    },
                    confirm_erase(accepts, delete),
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
                (
                    move || settings.is_some_and(|s| s.connections.with(|p| p.needs_you)),
                    move || state.tasks.needs_you(),
                ),
                choose,
                host_controls(host, header, state, move_host),
            ))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .relative()
                    .child(
                        body(move || shown().is_none())
                            .flex_col()
                            .child(when(task_open, move || {
                                tasks_view::task_header(state.tasks, heading.clone())
                            }))
                            .child(
                                view().flex_1().min_h(px(0.0)).child(typing_view::field(
                                    field,
                                    state.box_state(admitted),
                                    move || wide.get(),
                                    view()
                                        .size_full()
                                        .children(chat.map(|mount| mount.content(header)))
                                        .child(when(
                                            move || fresh.is_some_and(|fresh| fresh.get()),
                                            tasks_view::new_prompt,
                                        )),
                                    typing_view::BoxEvents {
                                        changed: edited,
                                        focused,
                                        dismiss,
                                        compose,
                                    },
                                )),
                            ),
                    )
                    .child(
                        body(move || inactive(Tab::Tasks) || shown().is_some())
                            .child(tasks_view::content(state.tasks, overview)),
                    )
                    .children(settings_panel),
            )
    }
}

fn preference(generation: u64, press: settings_view::PreferencePress) -> ViewPress {
    ViewPress::Settings(match press {
        settings_view::PreferencePress::Appearance(change) => {
            SettingsPress::Appearance { generation, change }
        }
        settings_view::PreferencePress::Voice(press) => SettingsPress::Voice { generation, press },
    })
}

/// Delete everything's final press from this host, sent only while it takes Settings input.
fn confirm_erase(
    accepts: impl Fn() -> bool + Copy + 'static,
    press: impl Fn(ViewPress) + Clone + 'static,
) -> impl Fn(u64, bool) + Clone + 'static {
    move |opening, remove_models| {
        if accepts() {
            press(ViewPress::Settings(SettingsPress::ConfirmErase {
                opening,
                remove_models,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::platform::TextEngine;
    use kumochi_shell_core::presence::navigation::Section;
    use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
    use nsh_core::element::{Component, NoEvent, Root, Runtime, Scope, create_root, size};
    use nsh_core::{Core, EventKind, EventPayload, MountItem};
    use std::time::Instant;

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

    #[test]
    fn a_chat_visit_retires_when_the_other_host_takes_the_shared_draft() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (natives, reports) = async_channel::unbounded();
        let [Some(Effect::ShowWindow { generation, .. }), ..] =
            Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Chat))
        else {
            panic!("the window was asked");
        };
        let conversation = Conversation::new(chat::Chat::default());
        let state = ViewState::with_chat(conversation);
        let [panel, window] = [(); 2].map(|()| Header {
            navigation: signal(Navigation::default()),
            admitted: signal(false),
            targets: None,
        });
        let panel_stamp = state.claim();
        let window_stamp = signal(None::<u64>);
        let a = panel.chat_mount(
            conversation,
            state.tasks(),
            move || state.owns(panel_stamp).then_some(chat::Host::Panel(1)),
            natives.clone(),
        );
        let (root, b) = create_root(|| {
            window.chat_mount(
                conversation,
                state.tasks(),
                move || {
                    window_stamp
                        .with(|stamp| stamp.is_some_and(|stamp| state.owns(stamp)))
                        .then_some(chat::Host::Window(generation))
                },
                natives,
            )
        });
        assert!(reports.is_empty());
        panel.admitted.set(true);
        let Ok(NativeEvent::Chat(old, chat::Input::Enter)) = reports.try_recv() else {
            panic!("the admitted panel entered Chat");
        };
        assert_eq!(old.host(), chat::Host::Panel(1));
        assert!(a.visit.with(|visit| visit.as_ref() == Some(&old)));

        window_stamp.set(Some(state.claim()));
        window.admitted.set(true);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == old
        ));
        let Ok(NativeEvent::Chat(current, chat::Input::Enter)) = reports.try_recv() else {
            panic!("the admitted window entered Chat");
        };
        assert_eq!(current.host(), chat::Host::Window(generation));
        assert!(a.visit.with(Option::is_none));
        assert!(b.visit.with(|visit| visit.as_ref() == Some(&current)));

        state.tasks().search.set("lisbon".into());
        window.navigate(None, state, |n| n.choose(Tab::Tasks, Intent::Roved));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == current
        ));
        let Ok(NativeEvent::Tasks(tasks, chat::TasksInput::Enter(words))) = reports.try_recv()
        else {
            panic!("the window entered Tasks");
        };
        assert_eq!(words, "lisbon", "the visit carries the field's words");
        assert_eq!(tasks.host(), current.host());
        window.navigate(None, state, |n| n.choose(Tab::Chat, Intent::Roved));
        let Ok(NativeEvent::Chat(reopened, chat::Input::Enter)) = reports.try_recv() else {
            panic!("returning to Chat created a new visit");
        };
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Tasks(visit, chat::TasksInput::Leave)) if visit == tasks
        ));
        assert_eq!(reopened.host(), current.host());
        assert!(reopened != current);
        root.dispose();
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == reopened
        ));
        assert!(reports.is_empty());
    }

    /// The panel's host reads its opening and draft stamp from cells it sets as it activates, so
    /// a visit reads them when admission comes, never as the mount first saw them.
    #[test]
    fn a_panel_activated_after_its_mount_enters_chat_and_tasks_as_that_opening() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (natives, reports) = async_channel::unbounded();
        let conversation = Conversation::new(chat::Chat::default());
        let state = ViewState::with_chat(conversation);
        let header = Header {
            navigation: signal(Navigation::default()),
            admitted: signal(false),
            targets: None,
        };
        let opening = std::rc::Rc::new(std::cell::Cell::new(None::<u64>));
        let writer = std::rc::Rc::new(std::cell::Cell::new(0_u64));
        let _mount = header.chat_mount(
            conversation,
            state.tasks(),
            {
                let (opening, writer) = (std::rc::Rc::clone(&opening), std::rc::Rc::clone(&writer));
                move || {
                    if !state.owns(writer.get()) {
                        return None;
                    }
                    opening.get().map(chat::Host::Panel)
                }
            },
            natives,
        );
        for id in [1, 2] {
            opening.set(Some(id));
            writer.set(state.claim());
            header.admitted.set(true);
            let Ok(NativeEvent::Chat(visit, chat::Input::Enter)) = reports.try_recv() else {
                panic!("opening {id} entered Chat once activated");
            };
            assert_eq!(visit.host(), chat::Host::Panel(id));
            header.navigate(None, state, |n| n.choose(Tab::Tasks, Intent::Roved));
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Chat(left, chat::Input::Leave)) if left == visit
            ));
            let Ok(NativeEvent::Tasks(tasks, chat::TasksInput::Enter(_))) = reports.try_recv()
            else {
                panic!("opening {id} entered Tasks");
            };
            assert_eq!(tasks.host(), chat::Host::Panel(id));
            header.admitted.set(false);
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Tasks(left, chat::TasksInput::Leave)) if left == tasks
            ));
            header.navigation.set(Navigation::default());
            assert!(reports.is_empty());
        }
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
                    typing_view::BoxState::fixture(state.draft, signal(true)),
                    || false,
                    (),
                    typing_view::BoxEvents {
                        changed: move |text: &str| state.edit(0, text),
                        focused: || {},
                        dismiss: || {},
                        compose: |_| {},
                    },
                )
            }))
        }
    }

    #[test]
    fn each_mounted_composer_observes_the_others_edits_and_clear() {
        let mut core = Core::new(TextEngine::default(), size(px(520.0), px(600.0)));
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

    #[test]
    fn a_ready_pair_replays_only_the_words_the_box_still_holds() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let state = ViewState::new();
        state.draft.set("bye".into());
        state.told(Told::Ready("hello".into()));
        assert_eq!(
            state.replay.get_untracked(),
            None,
            "an edit cancels the held send"
        );
        state.draft.set("hello".into());
        state.told(Told::Ready("hello".into()));
        assert_eq!(state.replay.get_untracked(), Some("hello".into()));
    }
    #[test]
    fn the_conversation_waits_for_the_page_of_what_the_box_addresses() {
        let (kumo, task) = (ThreadId(1), ThreadId(4));
        let open = Opened::Task {
            id: task,
            title: String::new(),
            group: None,
        };
        let on_task = Some(Target::Task(task));
        assert!(caught_up(on_task, &open, Some(task)));
        assert!(!caught_up(on_task, &open, Some(kumo)), "Kumo's rows");
        assert!(caught_up(Some(Target::Kumo), &open, Some(kumo)));
        assert!(
            !caught_up(Some(Target::Kumo), &open, Some(task)),
            "the task's rows"
        );
        assert!(!caught_up(Some(Target::New), &Opened::New, Some(kumo)));
        assert!(caught_up(Some(Target::New), &Opened::New, None));
        assert!(caught_up(on_task, &open, None), "offline, nothing comes");
    }

    #[test]
    fn a_task_named_before_browse_lists_it_reads_as_a_new_one() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let state = ViewState::new();
        let hint = state.box_state(signal(true)).hint;
        let open = |title: &str| {
            state.tasks.cards.set(Cards {
                open: Opened::Task {
                    id: ThreadId(4),
                    title: title.into(),
                    group: None,
                },
                ..Cards::default()
            });
        };
        open("");
        let _ = state.selected(Tab::Tasks);
        assert_eq!(hint.get_untracked(), "Start a task");
        open("Clouds deck");
        assert_eq!(hint.get_untracked(), "Message Clouds deck");
        let _ = state.selected(Tab::Chat);
        assert_eq!(hint.get_untracked(), "Message Kumo");
    }

    /// Words typed to Kumo stay Kumo's: each target's box keeps its own, and a new task named
    /// keeps the words its box held.
    #[test]
    fn each_target_keeps_its_own_words_and_a_named_new_task_keeps_its() {
        use crate::platform::shell::chat::tasks::{Cards, Opened};
        use kumochi_protocol::message::ThreadId;
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let state = ViewState::new();
        let open = |open: Opened| {
            state.tasks.cards.set(Cards {
                open,
                ..Cards::default()
            });
        };
        let task = |id| Opened::Task {
            id: ThreadId(id),
            title: format!("task {id}"),
            group: None,
        };
        state.draft.set("for kumo".into());
        open(task(4));
        let _ = state.selected(Tab::Tasks);
        assert_eq!(state.draft.get_untracked(), "", "a task's box starts empty");
        state.draft.set("for the task".into());
        let _ = state.selected(Tab::Chat);
        assert_eq!(state.draft.get_untracked(), "for kumo");
        let _ = state.selected(Tab::Tasks);
        assert_eq!(state.draft.get_untracked(), "for the task");
        open(Opened::Overview);
        open(task(5));
        assert_eq!(
            state.draft.get_untracked(),
            "",
            "another task's box is its own"
        );
        open(Opened::Overview);
        open(Opened::New);
        assert_eq!(state.draft.get_untracked(), "");
        state.draft.set("more about it".into());
        open(task(9));
        assert_eq!(
            state.draft.get_untracked(),
            "",
            "a task the pump didn't name is another target"
        );
        open(Opened::Overview);
        open(Opened::New);
        assert_eq!(state.draft.get_untracked(), "more about it");
        let named = |open| {
            state.tasks.cards.set(Cards {
                open,
                named: true,
                ..Cards::default()
            });
        };
        named(task(9));
        assert_eq!(
            state.draft.get_untracked(),
            "more about it",
            "named, the same task"
        );
        named(Opened::New);
        assert_eq!(
            state.draft.get_untracked(),
            "more about it",
            "refused back to New"
        );
        let _ = state.selected(Tab::Chat);
        assert_eq!(state.draft.get_untracked(), "for kumo");
    }
}
