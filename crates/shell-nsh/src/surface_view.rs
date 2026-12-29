//! The same content and focus targets mounted in the panel and in the normal window.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{OllamaModel, ThreadId};
use kumochi_shell_core::attach::AttachId;
use kumochi_shell_core::custody::{Field, SlotKey};
use kumochi_shell_core::link::InputFence;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::navigation::{
    Focus, Intent, Navigation, Row, Section, SettingsTarget,
};
use kumochi_shell_core::presence::wanted::{Landing, Tab};
use kumochi_shell_core::runs::{Models, Target};
use kumochi_shell_core::settings::{LocalPress, LocalStatus};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{self, Open};
use nsh_core::element::desktop::WindowRef;
use nsh_core::element::{
    Accessible, ElementRef, Interactive, IntoElement, Memo, Owner, ParentElement, Signal, Stored,
    Styled, View, cleanup, computed, effect, element_ref, on_key, pick_paths_for, provide_context,
    px, request_animation_frame, signal, spawn, stored, untracked, view, when,
};
use nsh_core::file_dialog::{FileFilter, OpenDialog, PickControl};

use super::tasks_view::{self, TasksState};
use super::typing_view::{self, EndShows, HeaderEnd, ICON_GAP, Presses};
use crate::platform::box_editor::{BoxEditor, Editors};
use crate::platform::chat_view::{self, Conversation};
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::chat::attach::FilePicked;
use crate::platform::shell::chat::boxed::BoxInput;
use crate::platform::shell::chat::compose::{self, Composer, Told};
use crate::platform::shell::chat::tasks::{Cards, Opened};
use crate::platform::shell::{NativeEvent, PeekCopy, SettingsPress, chat, connections};
use crate::platform::{Os, Watch};
use crate::ui::button::{Kind, compact, compact_height, compact_icon};
use crate::ui::focus;
use crate::ui::glyph;
use crate::ui::kumo::view::{HeaderKumo, header_face};
use crate::words::catalog;

/// What the file window offers. The worker decides by the bytes, whatever the name says.
const IMAGE_FILES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the native pick's retirement bit"
)]
fn file_picker_reply(retired: bool, reply: Result<Option<Vec<PathBuf>>, String>) -> FilePicked {
    match reply {
        _ if !retired => {
            tracing::warn!("image picker did not retire; screenshots disabled until restart");
            FilePicked::Lost
        }
        Ok(Some(paths)) => FilePicked::Files(paths),
        Ok(None) => FilePicked::Cancelled,
        Err(_) => {
            tracing::warn!("the image file window didn't open");
            FilePicked::Failed
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ViewState {
    navigation: Signal<Navigation>,
    /// The newest admitted host's stamp: only it reaches the pump's visit.
    writer: Signal<u64>,
    pub(super) chat: Option<Conversation>,
    composer: Signal<Composer>,
    /// Why each draft's last press sent nothing.
    refusals: Signal<Vec<(SlotKey, Text)>>,
    tasks: TasksState,
    presses: Stored<Presses>,
}

impl ViewState {
    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::make(None, None)
    }

    pub(super) fn with_chat(chat: Conversation, fence: Option<InputFence>) -> Self {
        Self::make(Some(chat), fence)
    }

    fn make(chat: Option<Conversation>, fence: Option<InputFence>) -> Self {
        Self {
            presses: stored(Presses { fence, over: None }),
            navigation: signal(Navigation::default()),
            writer: signal(0),
            chat,
            composer: signal(Composer::default()),
            refusals: signal(Vec::new()),
            tasks: TasksState::new(Editors::new()),
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_refuses(self, text: Text) {
        if let Some((slot, _)) = self.composer.with_untracked(|c| c.slot) {
            self.refuse(slot, Some(text));
        }
    }

    /// Each host's box and each card's reply field, as custody's editors.
    pub(super) fn editors(self) -> Editors {
        self.tasks.editors
    }

    /// What a box's presses use on their way to the pump.
    pub(super) fn presses(self) -> Stored<Presses> {
        self.presses
    }

    /// The Tasks tab's state, which both hosts share.
    pub(super) fn tasks(self) -> TasksState {
        self.tasks
    }

    pub(super) fn show_tasks(self, cards: chat::tasks::Cards) {
        self.tasks.show(cards);
    }

    pub(super) fn renamed(self, thread: ThreadId, notice: Option<Text>) {
        self.tasks.renamed(thread, notice);
    }

    fn box_state(self, admitted: Signal<bool>, editor: BoxEditor) -> typing_view::BoxState {
        let (navigation, cards) = (self.navigation, self.tasks.cards);
        let strings = catalog();
        typing_view::BoxState {
            editor,
            admitted,
            composer: self.composer,
            refusal: computed(move || self.refused()),
            seat: seat(navigation, cards),
            presses: self.presses,
            image_height: signal(px(0.0)),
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

    pub(super) fn dock_slot(self, tab: Tab) -> Option<SlotKey> {
        match self.tasks.cards.with(|c| addressed(tab, &c.open))? {
            Target::Kumo => Some(SlotKey::Kumo),
            Target::Task(id) => Some(SlotKey::Task(id)),
            Target::New => self.composer.with(|c| {
                let (slot, _) = c.slot?;
                matches!(slot, SlotKey::New(_)).then_some(slot)
            }),
        }
    }

    pub(super) fn composer(self, composer: Composer) {
        self.composer.set(composer);
    }

    /// Opens the system's file window for as many images as there is `room` for, over the host whose
    /// picture button asked, and answers for `id`. With no such host it answers as one that couldn't
    /// open. The pick is revoked, and answered as cancelled, if that window goes first.
    pub(super) fn pick_image(
        self,
        id: AttachId,
        room: usize,
        natives: Sender<NativeEvent>,
    ) -> Option<PickControl> {
        let words = catalog();
        let picked = self.presses.with(|p| p.over.take()).map(|window| {
            let images = FileFilter::new(words.get(Text::AttachWindowTypes), IMAGE_FILES);
            let several = room > 1;
            let title = if several {
                Text::AttachWindowTitleSeveral
            } else {
                Text::AttachWindowTitle
            };
            let dialog = OpenDialog::files()
                .multiple(several)
                .title(words.get(title))
                .filter(images);
            pick_paths_for(&window, dialog)
        });
        let cancel = picked.as_ref().map(nsh_core::element::OwnedPaths::control);
        drop(spawn(async move {
            let answer = match picked {
                None => FilePicked::Failed,
                Some(picked) => {
                    let control = picked.control();
                    let reply = picked.await;
                    file_picker_reply(control.retired(), reply)
                }
            };
            natives
                .send(NativeEvent::ImagePicked(id, answer))
                .await
                .ok();
        }));
        cancel
    }

    /// Custody's tells for one editor: a box's or a card's reply field.
    pub(super) fn told(self, told: Told) {
        use chat::boxed::BoxTold;

        let Told::Box(told) = told;
        if let BoxTold::Over(text) = told {
            self.refusals
                .update(|all| all.retain(|(_, said)| *said != text));
            return self.tasks.over(text);
        }
        let editors = self.tasks.editors;
        if editors.field(&told) == Field::Card {
            return self.tasks.told(told);
        }
        // An accepted send takes its draft's refusal with it, as an edit does, and so does the
        // line that says whose the words were.
        let (slot, refusal) = match &told {
            BoxTold::Kept { slot, text } => (*slot, Some(*text)),
            BoxTold::Clear { write, .. } => (editors.slot(write.editor), None),
            BoxTold::Remind { editor, .. } => (editors.slot(*editor), None),
            _ => (None, None),
        };
        editors.told(told);
        if let Some(slot) = slot {
            self.refuse(slot, refusal);
        }
    }

    /// Why `slot`'s last press sent nothing, if it did. Other drafts keep theirs.
    fn refuse(self, slot: SlotKey, why: Option<Text>) {
        self.refusals.update(|all| {
            all.retain(|(on, _)| *on != slot);
            all.extend(why.map(|text| (slot, text)));
        });
    }

    fn shown_slot(self) -> Option<SlotKey> {
        self.composer.with(|c| c.slot.map(|(slot, _)| slot))
    }

    /// Why the shown draft's last press sent nothing.
    fn refused(self) -> Option<Text> {
        let shown = self.shown_slot()?;
        (self.refusals).with(|all| {
            all.iter()
                .find(|(on, _)| *on == shown)
                .map(|(_, text)| *text)
        })
    }

    /// An edit clears the shown draft's refusal.
    fn edited(self) {
        if let Some(slot) = untracked(|| self.refused().and(self.shown_slot())) {
            self.refuse(slot, None);
        }
    }

    /// Selects `landing` for the next show.
    pub(super) fn selected(self, landing: Landing) -> Navigation {
        let mut navigation = self.navigation.get_untracked();
        match landing {
            Landing::Settings(target) => {
                navigation.settings(Some(target));
            }
            Landing::Tab(_) | Landing::NewTask => {
                navigation.choose(landing.tab(), Intent::Roved);
            }
        }
        self.navigation.set(navigation);
        navigation
    }

    pub(super) fn claim(self) -> u64 {
        let stamp = self.writer.get_untracked().wrapping_add(1);
        self.writer.set(stamp);
        stamp
    }

    pub(super) fn owns(self, stamp: u64) -> bool {
        self.writer.with(|writer| *writer == stamp)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldLanding {
    OnFocus(Landing),
    AwaitingSample {
        landing: Landing,
        serial: u64,
        due: Instant,
    },
}

impl FieldLanding {
    pub(super) fn target(self) -> Landing {
        match self {
            Self::OnFocus(landing) | Self::AwaitingSample { landing, .. } => landing,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub(super) navigation: Signal<Navigation>,
    pub(super) admitted: Signal<bool>,
    /// A Settings row a link landed on, until the view reveals and focuses it.
    pub(super) row: Signal<Option<Row>>,
    pub(super) targets: Option<HeaderTargets>,
}

#[derive(Clone, Copy)]
pub(super) struct HeaderTargets {
    tabs: [ElementRef; 3],
    sections: settings_view::SectionRefs,
    deferred_landing: Option<Stored<Option<FieldLanding>>>,
    pub(super) end: HeaderEnd,
}

impl Header {
    pub(super) fn mounted(
        navigation: Navigation,
        deferred_landing: Option<Stored<Option<FieldLanding>>>,
    ) -> Self {
        Self {
            navigation: signal(navigation),
            admitted: signal(false),
            row: signal(None),
            targets: Some(HeaderTargets {
                tabs: std::array::from_fn(|_| element_ref()),
                sections: settings_view::section_refs(),
                deferred_landing,
                end: HeaderEnd::mounted(),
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
        if let Some(landing) = self.targets.and_then(|targets| targets.deferred_landing) {
            landing.replace(None);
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
            Focus::Row(row) => self.row.set(Some(row)),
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
    pub(super) editor: BoxEditor,
    pub(super) state: ViewState,
    pub(super) mood: Option<Signal<Mood>>,
    pub(super) settings: Option<Settings>,
    pub(super) window: Option<WindowRef>,
    /// The panel's Dismiss one…: its row between the header and the conversation, and its icon in
    /// the header of a short panel.
    pub(super) dismiss_one: Option<[View; 2]>,
    /// The header's own Kumo; none where the overlay draws him there.
    pub(super) kumo: Option<HeaderKumo>,
    pub(super) chat: Option<ChatMount>,
}

pub(super) struct ChatMount {
    conversation: Conversation,
    visit: Signal<Option<chat::Visit>>,
    tasks: Signal<Option<chat::Visit>>,
    natives: Sender<NativeEvent>,
    presses: Stored<Presses>,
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

    /// The box's asks for the visit this host shows, as `editing` routes them. A press with the
    /// screen ticked reads `counter`, then `pointed`, here on the engine's thread, before it
    /// queues for the pump ([`BoxInput::aimed`]).
    fn composing(
        mount: Option<&Self>,
        editors: Editors,
        counter: Option<fn() -> i64>,
        pointed: fn() -> Option<(ReleasePointer, Option<DisplayId>)>,
    ) -> impl Fn(compose::Input) + Clone + 'static {
        fn boxed(input: &compose::Input) -> Option<&BoxInput> {
            match input {
                compose::Input::Box(input) => Some(input),
                _ => None,
            }
        }
        let route = Self::editing(mount, |m| m.visit, editors, boxed, NativeEvent::Compose);
        let stops = mount.map(|m| (m.visit, m.presses));
        move |input| match input {
            compose::Input::Stop(stop) => {
                // With no visit to go with, a Stop does nothing, its hold's input included.
                if let Some((visit, presses)) = stops
                    && visit.get_untracked().is_some()
                {
                    presses.with(|p| compose::press_stop(stop, p.fence.as_ref(), &route));
                }
            }
            compose::Input::Box(input) => {
                route(compose::Input::Box(input.aimed(counter, pointed)));
            }
            input => route(input),
        }
    }

    /// A Needs you card's reply field's asks for the Tasks visit, as `editing` routes them.
    fn replying(
        mount: Option<&Self>,
        editors: Editors,
    ) -> impl Fn((ThreadId, BoxInput)) + Clone + 'static {
        #[expect(
            clippy::unnecessary_wraps,
            reason = "editing's projection is optional, since most of the box's asks are no editor's"
        )]
        fn boxed((_, input): &(ThreadId, BoxInput)) -> Option<&BoxInput> {
            Some(input)
        }
        let card = |visit, (thread, input)| {
            NativeEvent::Tasks(visit, chat::TasksInput::Card(thread, input))
        };
        Self::editing(mount, |m| m.tasks, editors, boxed, card)
    }

    /// A custody editor's asks for the visit this host shows. A leave, late words and a write's
    /// answer go with the last visit it showed when none shows now: custody counts them whatever
    /// the visit (B3). That visit is plain memory, so an editor leaving after its host's content
    /// went still reaches it. An entry with no visit to go with is answered as a stale one, so its
    /// editor asks again once the visit's next projection reaches it.
    fn editing<T: 'static>(
        mount: Option<&Self>,
        visit: fn(&Self) -> Signal<Option<chat::Visit>>,
        editors: Editors,
        boxed: fn(&T) -> Option<&BoxInput>,
        event: fn(chat::Visit, T) -> NativeEvent,
    ) -> impl Fn(T) + Clone + 'static {
        let route = mount.map(|m| (visit(m), m.natives.clone(), Rc::new(RefCell::new(None))));
        move |input| {
            let Some((visit, natives, last)) = &route else {
                return;
            };
            let now = untracked(|| visit.try_get()).flatten();
            if now.is_some() {
                last.borrow_mut().clone_from(&now);
            }
            let any = matches!(
                boxed(&input),
                Some(BoxInput::Leave { .. } | BoxInput::Late { .. } | BoxInput::Answered { .. })
            );
            match now.or_else(|| any.then(|| last.borrow().clone())?) {
                Some(visit) => drop(natives.try_send(event(visit, input))),
                None => {
                    if let Some(BoxInput::Enter { editor, .. }) = boxed(&input) {
                        editors.unrouted(*editor);
                    }
                }
            }
        }
    }

    fn content(
        self,
        header: Header,
        field: ElementRef,
        moves: chat_view::Moves,
        connections: impl Fn() + 'static,
        room: typing_view::Room,
        host: HostKind,
    ) -> (impl IntoElement, impl IntoElement) {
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
        let (history, recovery) = chat_view::content(
            conversation,
            field,
            active,
            visit,
            move |visit, input| {
                drop(natives.try_send(NativeEvent::Chat(visit, input)));
            },
            connections,
            (moves, room, host),
        );
        (
            view()
                .flex_grow(1.0)
                .flex_shrink_0()
                .flex_col()
                .style_with(move |s| if active() { s } else { s.hidden() })
                .accessibility_elements_hidden(move || !active())
                .child(history),
            recovery,
        )
    }
}

impl Header {
    /// Whether a conversation shows: Kumo's on Chat, or a task's on Tasks.
    pub(super) fn converses(self, tasks: TasksState) -> bool {
        tasks
            .cards
            .with(|c| addressed(self.navigation.get().tab(), &c.open).is_some())
    }

    pub(super) fn selected_tab(self) -> Option<ElementRef> {
        typing_view::tab_ref(self.targets?.tabs, self.navigation.get_untracked().tab())
    }

    pub(super) fn chat_mount(
        self,
        conversation: Conversation,
        tasks: TasksState,
        host: impl Fn() -> Option<chat::Host> + 'static,
        natives: Sender<NativeEvent>,
        presses: Stored<Presses>,
    ) -> ChatMount {
        let navigation = self.navigation;
        let converses = computed(move || self.converses(tasks));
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
        // Read again at each admission: a host's cells change with no signal, but admission is
        // one, so the memo `visits` keeps over this is re-read when they change.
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
            presses,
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

/// Advances each time the box comes to address another conversation, so its field is made again
/// for it. New and the task the pump named from it, or refused back to New, keep one seat, as
/// custody keeps one slot; a pass through the overview back to the same target keeps it too.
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

pub(super) fn manage_usage(settings: Option<Settings>) -> Memo<bool> {
    computed(move || settings.is_some_and(|s| s.connections.with(|p| p.can_manage_usage)))
}

/// Whether the box's chip takes a press, so its picker can open.
fn picks(composer: Signal<Composer>) -> Memo<bool> {
    computed(move || composer.with(|c| !c.chip.read_only))
}

fn body(inactive: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .absolute()
        .size_full()
        .style_with(move |s| if inactive() { s.hidden() } else { s })
        .accessibility_elements_hidden(inactive)
}

fn crash_offer(
    header: Header,
    state: ViewState,
    field: ElementRef,
    settings: Option<Settings>,
    mount: Option<&ChatMount>,
) -> nsh_core::element::If {
    use crate::platform::erase::Page;
    use crate::ui::{button::action, text::muted};
    use kumochi_shell_core::{link::LinkState, runs::EraseStatus};

    let shown = signal(false);
    if let Some(settings) = settings
        && let Some(claim) = settings.reports
        && let Some(mount) = mount
    {
        let (chat, visit, caught_up) = (mount.conversation, mount.visit, mount.caught_up);
        let eligible = computed(move || {
            if !header.admitted.get()
                || header.navigation.get().tab() != Tab::Chat
                || !caught_up.get()
                || state.refused().is_some()
                || chat.covered()
                || !chat.ready_for_report()
                || state.composer.with(|c| {
                    !c.online
                        || c.held.is_some()
                        || c.asking.is_some()
                        || c.given_back.is_some()
                        || c.reply_notice.is_some()
                })
            {
                return None;
            }
            let id = visit.with(|v| v.as_ref().map(chat::Visit::id))?;
            settings.screen.with(|s| {
                (s.page == Page::Hidden
                    && s.link == LinkState::Connected
                    && s.retry.is_none()
                    && s.status == EraseStatus::Available)
                    .then_some((id, s.appearance_generation?))
            })
        });
        effect(move || {
            shown.set(false);
            if let Some((_, connection)) = eligible.get()
                && settings.checked_panics.replace(Some(connection)) != Some(connection)
            {
                claim(shown);
            }
        });
    }
    when(
        move || shown.get(),
        move || {
            let words = catalog();
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .px(typing_view::header_side)
                .py(px(4.0))
                .accessibility_live_region(|| nsh_core::LiveRegion::Polite)
                .child(muted(words.with_app(Text::StoppedUnexpectedly)))
                .child(action(
                    words.get(Text::ReportProblem),
                    Kind::Link,
                    || false,
                    move || {
                        if shown.get_untracked() {
                            shown.set(false);
                            header.navigate(Some(field), state, |n| {
                                n.settings(Some(SettingsTarget::Row(Row::ReportProblem)))
                            });
                        }
                    },
                ))
                .child(action(
                    words.get(Text::DismissNotice),
                    Kind::Quiet,
                    || false,
                    move || {
                        shown.set(false);
                        field.focus();
                    },
                ))
        },
    )
}

/// Which of the two hosts shows the tabs.
#[derive(Clone, Copy)]
pub(crate) enum HostKind {
    Panel,
    Window,
}

fn host_controls(
    host: HostKind,
    header: Header,
    state: ViewState,
    press: impl Fn(ViewPress) + 'static,
    kumo: Option<(HeaderKumo, Settings)>,
    (dismiss, end): (Option<View>, HeaderEnd),
) -> (
    impl IntoElement,
    View,
    Option<View>,
    impl IntoElement,
    HeaderEnd,
) {
    let floating = matches!(host, HostKind::Window);
    let Header {
        navigation,
        admitted,
        ..
    } = header;
    let name = catalog().get(if floating {
        Text::BackToDock
    } else {
        Text::OpenAsWindow
    });
    let off = move || !admitted.get();
    let press = Rc::new(move || {
        if admitted.get_untracked() {
            let navigation = navigation.get_untracked();
            state.navigation.set(navigation);
            press(ViewPress::Move(navigation.tab()));
        }
    });
    let shows = move |what| move || end.shows.get() == what;
    let (label, pressed) = (name.clone(), Rc::clone(&press));
    // Only the pop-out's button keeps its words; the panel's is the icon at every height.
    let in_words = when(
        move || floating && end.shows.get() == EndShows::Words,
        move || {
            let pressed = Rc::clone(&pressed);
            compact(label.clone(), Kind::Secondary, off).on_press(move || pressed())
        },
    );
    let as_icon = when(
        move || match end.shows.get() {
            EndShows::Words => !floating,
            shows => matches!(shows, EndShows::BothIcons | EndShows::WindowIcon),
        },
        move || {
            let pressed = Rc::clone(&press);
            view()
                .style_when(shows(EndShows::BothIcons), |s| s.ms(px(ICON_GAP)))
                .child(
                    compact_icon(name.clone(), glyph::AS_WINDOW, Kind::Quiet, off)
                        .on_press(move || pressed()),
                )
        },
    );
    (
        view().size(px(40.0)).children(kumo.map(|(kumo, settings)| {
            when(
                move || admitted.get(),
                move || header_face(kumo.clone(), settings.appearance.saved, settings.heard),
            )
        })),
        // The status sits in what drags the pop-out.
        view().window_drag(floating),
        dismiss,
        // A press focuses the button it lands on, except in a `focusable(false)` view: the keys
        // typed as the box moves hosts stay in the box, and the button stays a Tab stop (B2).
        view().focusable(false).child(in_words).child(as_icon),
        end,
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
        focused: impl Fn() + 'static,
        dismiss: impl Fn() + 'static,
    ) -> impl IntoElement {
        let Self {
            header,
            field,
            editor,
            state,
            mood,
            settings,
            window,
            dismiss_one,
            kumo,
            chat,
        } = self;
        let Header {
            navigation,
            admitted,
            row,
            targets,
        } = header;
        let targets = targets.expect("a mounted header has its focus targets");
        let [dismiss_row, dismiss_icon] = dismiss_one.map_or([None, None], |views| views.map(Some));
        let end = if window.is_some() {
            targets.end.in_words()
        } else {
            targets.end
        };
        on_key("mod+,", move |_| {
            header.navigate(Some(field), state, |n| n.settings(None));
        });
        let choose =
            move |tab, intent| header.navigate(Some(field), state, |n| n.choose(tab, intent));
        let inactive = move |tab| navigation.get().tab() != tab;
        let cards = state.tasks.cards;
        let shown = move || cards.with(|c| addressed(navigation.get().tab(), &c.open));
        let task_open = move || !inactive(Tab::Tasks) && shown().is_some();
        let named = catalog();
        let peek = nsh_core::element::global::<PeekCopy>();
        let word = move || {
            let mood = mood?.get();
            if mood == Mood::Ready {
                return None;
            }
            if mood == Mood::Failed && peek.with(|copy| copy.status == Text::HoldEmpty) {
                return Some((
                    named.get(Text::KumoNoSpeech),
                    Some(named.get(Text::HoldEmpty).into()),
                ));
            }
            let word = mood.word();
            let task = cards.with(|c| match &c.open {
                Opened::Task { title, .. } if task_open() && !title.is_empty() => {
                    Some(title.clone())
                }
                _ => None,
            });
            let status = task.map_or_else(
                || named.get(word),
                |task| named.state_with_task(word, &task),
            );
            Some((status, None))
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
        let compose =
            ChatMount::composing(mount, state.editors(), Os::RELEASE_COUNTER, Os::pointed);
        let boxed = state.box_state(admitted, editor);
        // A box whose last entry was refused enters again as its host's visit begins.
        let visit = mount.map(|m| m.visit);
        let offer = crash_offer(header, state, field, settings, mount);
        effect(move || {
            if visit.is_some_and(|visit| visit.with(Option::is_some)) {
                let slot = boxed.composer.with_untracked(|c| c.slot);
                untracked(|| boxed.editor.follow(slot));
            }
        });
        let route = ChatMount::route(mount, |m| m.tasks, NativeEvent::Tasks);
        // A card's field is a custody editor whose leave may come after this content is gone.
        let reply = ChatMount::replying(mount, state.editors());
        // New task hands the box the focus once it shows, as Chat's Composer focus does.
        let starting = signal(false);
        let overview = move |input: chat::TasksInput| {
            if let chat::TasksInput::Card(thread, input) = input {
                return reply((thread, input));
            }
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
        let dismiss: Rc<dyn Fn()> = Rc::new(dismiss);
        provide_context(focus::Escape(Rc::clone(&dismiss)));
        let fields = press.clone();
        provide_context(settings_view::FieldEscape(Rc::new(move |field| {
            fields(ViewPress::Settings(SettingsPress::Escape(field)));
        })));
        let stays = Owner::current();
        let carry = overview.clone();
        let open_connections = move || {
            header.navigate(Some(field), state, |n| {
                n.settings(Some(SettingsTarget::Section(Section::Connections)))
            });
        };
        let conversation = chat.as_ref().map(|mount| mount.conversation);
        // An expanded picture or video is mounted beside this content, not in it, and is no dialog that
        // would keep Tab and a screen reader to itself.
        let covered = computed(move || {
            visit.is_some_and(|visit| visit.with(Option::is_some))
                && conversation.is_some_and(Conversation::covered)
        });
        let room = typing_view::Room::new(&boxed, move || tasks.renaming.with(Option::is_some));
        let choose = move |tab, intent| {
            if tab == Tab::Tasks && !inactive(Tab::Tasks) {
                room.show_heading();
            }
            choose(tab, intent);
        };
        let (history, recovery) = chat
            .map(|mount| {
                mount.content(
                    header,
                    field,
                    chat_view::Moves {
                        manage_usage: manage_usage(settings),
                        pick_model: picks(boxed.composer),
                    },
                    open_connections,
                    room,
                    host,
                )
            })
            .unzip();
        let settings_panel = settings.map(|settings| {
            let (save, delete, connect) = (press.clone(), press.clone(), press);
            let accepts = move || admitted.get() && !inactive(Tab::Settings);
            let start = signal(None::<(u64, OllamaModel)>);
            let saving = stored(false);
            effect(move || {
                let Some((generation, model)) = start.get() else {
                    return;
                };
                let ready = settings.screen.with(|s| {
                    let local = s.local.as_ref()?;
                    if local.status == Some(LocalStatus::Text(Text::SettingsSaving)) {
                        saving.replace(true);
                    }
                    if s.appearance_generation != Some(generation)
                        || !accepts()
                        || navigation.get().section() != Section::Models
                        || saving.get()
                            && matches!(
                                local.status,
                                Some(
                                    LocalStatus::Error(_)
                                        | LocalStatus::Text(Text::LocalGone | Text::LocalRemote)
                                )
                            )
                        || local.download.is_none_or(|d| d.model != model)
                    {
                        return None;
                    }
                    Some(local.chat_ready == Some(model))
                });
                if ready != Some(false) {
                    start.set(None);
                    if ready == Some(true) {
                        stays.run(|| choose(Tab::Chat, Intent::Activated));
                    }
                }
            });
            body(move || inactive(Tab::Settings))
                .p(px(16.0))
                .child(settings_view::content(
                    settings,
                    move || navigation.get().section(),
                    row,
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
                            if let settings_view::PreferencePress::Local(local) = &press {
                                match local {
                                    LocalPress::UseForChat(model) => {
                                        saving.replace(false);
                                        start.set(Some((generation, *model)));
                                    }
                                    LocalPress::Shown | LocalPress::Discover => (),
                                    _ => start.set(None),
                                }
                            }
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
            .disabled(move || covered.get())
            .accessibility_elements_hidden(move || covered.get())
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
                host_controls(
                    host,
                    header,
                    state,
                    move_host,
                    kumo.zip(settings),
                    (dismiss_icon, end),
                ),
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
                                    .children(dismiss_row.map(|row| {
                                        view()
                                            .flex_shrink_0()
                                            .min_h(move || {
                                                if end.icons() || room.tight() {
                                                    px(0.0)
                                                } else {
                                                    compact_height()
                                                }
                                            })
                                            .child(row)
                                    }))
                                    .child(
                                        view().flex_1().min_h(px(0.0)).child(typing_view::field(
                                            field,
                                            &boxed,
                                            wide,
                                            (
                                                [
                                                    offer,
                                                    when(task_open, move || {
                                                        tasks_view::task_header(
                                                            tasks,
                                                            wide,
                                                            move || room.short_name(),
                                                            heading.clone(),
                                                        )
                                                    }),
                                                    when(task_open, move || {
                                                        tasks_view::stopped_line(
                                                            tasks,
                                                            carry.clone(),
                                                            field,
                                                        )
                                                    }),
                                                ],
                                                view()
                                                    .flex_grow(1.0)
                                                    .flex_shrink_0()
                                                    .flex_col()
                                                    .children(history)
                                                    .child(when(
                                                        move || fresh.is_some_and(|f| f.get()),
                                                        tasks_view::new_prompt,
                                                    )),
                                            ),
                                            (recovery, room),
                                            typing_view::BoxEvents {
                                                changed: move |_: &str| state.edited(),
                                                focused,
                                                dismiss: move || dismiss(),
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
        settings_view::PreferencePress::Grant(press) => SettingsPress::Grant { generation, press },
        settings_view::PreferencePress::Pick(input) => SettingsPress::Pick { generation, input },
        settings_view::PreferencePress::Local(press) => SettingsPress::Local { generation, press },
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
