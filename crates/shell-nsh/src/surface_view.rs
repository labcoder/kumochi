//! The same content and focus targets mounted in the panel and in the normal window.

use std::rc::Rc;

use async_channel::Sender;
use kumochi_protocol::message::ThreadId;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{
    Focus, Intent, Navigation, Section, SettingsTarget,
};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::runs::{Models, Target};
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{self, Open};
use nsh_core::element::desktop::WindowRef;
use nsh_core::element::{
    Accessible, ElementRef, Interactive, IntoElement, Memo, Owner, ParentElement, Signal, Stored,
    Styled, View, cleanup, computed, effect, element_ref, on_key, provide_context, px,
    request_animation_frame, signal, stored, view, when,
};

use super::tasks_view::{self, TasksState};
use super::typing_view;
use crate::platform::chat_view::{self, Conversation};
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::chat::compose::{Composer, Told};
use crate::platform::shell::chat::tasks::{Cards, Opened};
use crate::platform::shell::{NativeEvent, SettingsPress, chat, connections};
use crate::ui::button::{Kind, compact};
use crate::ui::focus;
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
    held: Stored<Held>,
}

/// What the box addresses, and each other target's words while it doesn't show.
type Held = (Option<Target>, Vec<(Target, String)>);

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
            held: stored((Some(Target::Kumo), Vec::new())),
        };
        keep_drafts(state.navigation, state.tasks.cards, state.draft, state.held);
        state
    }

    /// The Tasks tab's state, which both hosts share.
    pub(super) fn tasks(self) -> TasksState {
        self.tasks
    }

    pub(super) fn show_tasks(self, cards: chat::tasks::Cards) {
        self.tasks.cards.set(cards);
    }

    pub(super) fn answered(self, thread: ThreadId, draft: &chat::tasks::Draft, told: Told) {
        self.tasks.answered(thread, draft, told);
    }

    pub(super) fn renamed(self, thread: ThreadId, notice: Option<Text>) {
        self.tasks.renamed(thread, notice);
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
            seat: seat(navigation, cards),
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
            Told::Answered {
                sent,
                submission,
                to,
            } => {
                // An answer that lands after a switch settles the words parked for its target.
                let moved = self.held.with(|(now, parked)| {
                    let moved = *now != Some(to);
                    if moved {
                        for (_, words) in parked.iter_mut().filter(|(key, _)| *key == to) {
                            typing::settle(words, &sent, submission);
                        }
                        parked.retain(|(_, words)| !words.is_empty());
                    }
                    moved
                });
                let mut draft = self.draft.get_untracked();
                typing::settle(&mut draft, &sent, submission);
                if !moved && self.draft.with_untracked(|old| *old != draft) {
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
            Told::Restore { words, to } => {
                // Words given back while another target shows wait parked for theirs.
                let named = self.tasks.cards.with_untracked(|c| c.named);
                let words = self.held.with(|(now, parked)| {
                    if *now == Some(to) || named && new_and_its_task(*now, Some(to)) {
                        return Some(words);
                    }
                    if !parked.iter().any(|(key, _)| *key == to) {
                        parked.push((to, words.as_str().to_owned()));
                    }
                    None
                });
                if let Some(words) =
                    words.and_then(|words| typing::restore(&self.draft.get_untracked(), words))
                {
                    self.draft.set(words.as_str().to_owned());
                }
            }
            // shortcut: no box mounts as a custody editor yet, so none is told; the box view
            // moving over (OSC-1670) handles these.
            Told::Box(_) => {}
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
            Focus::Composer => field.into_iter().for_each(typing_view::focus_box),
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

    fn content(
        self,
        header: Header,
        field: ElementRef,
        connections: impl Fn() + 'static,
    ) -> impl IntoElement {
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
                field,
                active,
                visit,
                move |visit, input| {
                    drop(natives.try_send(NativeEvent::Chat(visit, input)));
                },
                connections,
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
        let cards = tasks.cards;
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
        // Both visits are current only while the Tasks tab shows a task or New, so this reads no
        // tab: another reader of it would reorder the visits' Leave and Enter. Told once per pane
        // and visit pair, never by a Chat entry alone.
        let entered = computed(move || {
            let (tasks, composer) = (tasks.get()?, visit.get()?);
            let pane = cards
                .with(|c| matches!(c.open, Opened::New | Opened::Task { .. }).then_some(c.pane))?;
            Some((tasks, composer, pane))
        });
        let told = natives.clone();
        effect(move || {
            if let Some((tasks, composer, pane)) = entered.get() {
                let input = chat::TasksInput::DetailEntered { composer, pane };
                drop(told.try_send(NativeEvent::Tasks(tasks, input)));
            }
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
fn keep_drafts(
    navigation: Signal<Navigation>,
    cards: Signal<Cards>,
    draft: Signal<String>,
    held: Stored<Held>,
) {
    effect(move || {
        let (to, named) = cards.with(|c| (addressed(navigation.get().tab(), &c.open), c.named));
        held.with(|(from, parked)| {
            if *from == to {
                return;
            }
            if !(named && new_and_its_task(*from, to)) {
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
    });
}

/// Advances each time the box comes to address another conversation, so its field is made again
/// for it. New and the task the pump named from it, or refused back to New, keep one seat, as they
/// keep their words; a pass through the overview back to the same target keeps it too.
/// shortcut: restates `keep_drafts`' "same box" rule, until custody row 2 replaces both.
fn seat(navigation: Signal<Navigation>, cards: Signal<Cards>) -> Memo<u64> {
    let shown = std::cell::Cell::new((None::<Target>, 0));
    computed(move || {
        let (to, named) = cards.with(|c| (addressed(navigation.get().tab(), &c.open), c.named));
        let (last, seat) = shown.get();
        let moved = last.zip(to).is_some_and(|(last, to)| {
            last != to && !(named && new_and_its_task(Some(last), Some(to)))
        });
        let seat = seat + u64::from(moved);
        shown.set((to.or(last), seat));
        seat
    })
}

/// Whether `from` and `to` are New and a task: one box when the pump moved between them
/// (`Cards.named`).
fn new_and_its_task(from: Option<Target>, to: Option<Target>) -> bool {
    matches!(
        (from, to),
        (Some(Target::New), Some(Target::Task(_))) | (Some(Target::Task(_)), Some(Target::New))
    )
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
                .is_some_and(|s| tasks::wide(s.content_bounds.size.width.0))
        });
        let (move_host, mount) = (press.clone(), chat.as_ref());
        let compose = ChatMount::route(mount, |m| m.visit, NativeEvent::Compose);
        let route = ChatMount::route(mount, |m| m.tasks, NativeEvent::Tasks);
        // New task hands the box the focus once it shows, as Chat's Composer focus does.
        let starting = signal(false);
        let overview = move |input: chat::TasksInput| {
            starting.set(matches!(input, chat::TasksInput::Open(Open::New)));
            route(input);
        };
        // The next target shown spends the press: one that never reached New can't focus later.
        let target = computed(shown);
        effect(move || {
            if let Some(to) = target.get()
                && starting.get_untracked()
            {
                starting.set(false);
                if to == Target::New {
                    typing_view::focus_box(field);
                }
            }
        });
        let (heading, asked, listed, fresh) = (
            overview.clone(),
            overview.clone(),
            overview.clone(),
            chat.as_ref().map(|m| m.fresh),
        );
        let wide = move || wide.get();
        let tasks = state.tasks.for_host();
        provide_context(focus::Home(
            typing_view::tab_ref(targets.tabs, Tab::Tasks).expect("the header has a Tasks tab"),
        ));
        let stays = Owner::current();
        let carry = overview.clone();
        let settings_panel = settings.map(|settings| {
            let (save, delete, connect) = (press.clone(), press.clone(), press);
            let accepts = move || admitted.get() && !inactive(Tab::Settings);
            body(move || inactive(Tab::Settings))
                .p(px(16.0))
                .child(settings_view::content(
                    settings,
                    move || navigation.get().section(),
                    (
                        move || if wide() { px(190.0) } else { px(136.0) },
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
                            .flex_row()
                            .child(tasks_view::sidebar(
                                tasks,
                                move || wide() && task_open(),
                                listed,
                            ))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full()
                                    .flex_col()
                                    .child(when(task_open, move || {
                                        tasks_view::task_header(tasks, wide, heading.clone())
                                    }))
                                    .child(when(task_open, move || {
                                        tasks_view::stopped_line(tasks, carry.clone(), field)
                                    }))
                                    .child(
                                        view().flex_1().min_h(px(0.0)).child(typing_view::field(
                                            field,
                                            state.box_state(admitted),
                                            wide,
                                            view()
                                                .size_full()
                                                .children(chat.map(|mount| {
                                                    mount.content(header, field, move || {
                                                        header.navigate(Some(field), state, |n| {
                                                            n.settings(Some(
                                                                SettingsTarget::Section(
                                                                    Section::Connections,
                                                                ),
                                                            ))
                                                        });
                                                    })
                                                }))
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
                            ),
                    )
                    .child(
                        body(move || inactive(Tab::Tasks) || shown().is_some())
                            .child(tasks_view::content(tasks, wide, overview)),
                    )
                    .children(settings_panel),
            )
            // A confirmed delete takes away the control that asked, so the focus goes to the
            // Tasks tab, which stays. The frame is waited for here, as the question is gone by then.
            .child(tasks_view::delete_question(tasks, asked, move || {
                stays.run(|| {
                    drop(request_animation_frame(move |_| {
                        typing_view::focus_tab(targets.tabs, Tab::Tasks);
                    }));
                });
            }))
    }
}

fn preference(generation: u64, press: settings_view::PreferencePress) -> ViewPress {
    ViewPress::Settings(match press {
        settings_view::PreferencePress::Appearance(change) => {
            SettingsPress::Appearance { generation, change }
        }
        settings_view::PreferencePress::Voice(press) => SettingsPress::Voice { generation, press },
        settings_view::PreferencePress::General(press) => {
            SettingsPress::General { generation, press }
        }
        settings_view::PreferencePress::Privacy(press) => {
            SettingsPress::Privacy { generation, press }
        }
        settings_view::PreferencePress::Pick(input) => SettingsPress::Pick { generation, input },
        settings_view::PreferencePress::Open(document) => SettingsPress::OpenDocument {
            generation,
            document,
        },
    })
}

/// Delete everything's final press from this host, sent only while it takes Settings input.
fn confirm_erase(
    accepts: impl Fn() -> bool + Copy + 'static,
    press: impl Fn(ViewPress) + Clone + 'static,
) -> impl Fn(u64, Models) + Clone + 'static {
    move |opening, models| {
        if accepts() {
            press(ViewPress::Settings(SettingsPress::ConfirmErase {
                opening,
                models,
            }));
        }
    }
}

#[cfg(test)]
#[path = "surface_view/tests.rs"]
mod tests;
