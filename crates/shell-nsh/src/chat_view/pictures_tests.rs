//! A settled conversation mounted with a drawing the test answers by hand.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::SystemTime;

use async_channel::Receiver;
use kumochi_protocol::message::{
    CallOutcome, ClearChatOutcome, DataToBrain, DataToShell, EraseState, EventId, Incarnation,
    PageEvent, PageEventKind, PageOf, Phase, RunId, ThreadId, Tool, Work,
};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};
use kumochi_shell_core::svg_draw::Refusal;
use kumochi_shell_core::threads::chat::Reading;
use kumochi_shell_core::threads::{HistoryEdge, Threads};
use nsh_core::element::{
    Accessible, Component, Element, ElementRef, IntoElement, JsEvent, NoEvent, ParentElement, Root,
    Scope, Styled, computed, effect, element_ref, view,
};
use nsh_core::geometry::{Point, Points, Size, point};
use nsh_core::platform::{Appearance, Os};
use nsh_core::tailwind::state::FOCUSED;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command, Core, EdgeInsets, EventKind, EventPayload,
    KeyEvent, MountItem, NodeId, PayloadValue, PressEvent, ROOT_ID, ViewKind, ViewProps,
    WheelDelta, WheelEvent,
    keymap::{Keymap, Keystroke, Modifiers},
};

use super::super::clip::Preview;
use super::super::{Conversation, LIST_TOP, Moves, content, under_newest};
use super::*;
use crate::platform::shell::Shell;
use crate::platform::shell::chat::{Chat, Host, Input, Visit};
use crate::platform::typing_view::Room;
use crate::ui::control::RING_REACH;

#[cfg(windows)]
#[path = "pictures_worker_tests.rs"]
mod worker;

const SVG: &str = "<svg viewBox=\"0 0 40 20\"><rect/></svg>";
const CHART: &str = "flowchart LR\nA --> B";
pub(in super::super) const MAIN: ThreadId = ThreadId(1);

fn fenced(source: &str) -> String {
    format!("```svg\n{source}\n```")
}

fn charted(source: &str) -> String {
    format!("```mermaid\n{source}\n```")
}

/// A drawing the shell asked for, which waits for its answer.
struct Asked {
    source: String,
    form: Form,
    cancel: Cancel,
    answer: mpsc::Sender<Drawn>,
}

struct App;

/// Told the conversation and whether its host is active.
type Told = Box<dyn FnOnce(Conversation, Signal<bool>)>;
type Fixture = (Chat, Option<Draw>, Option<Preview>, Receiver<Told>, Sent);
/// What the list told the shell, which hears it only from [`Mounted::hear_list`].
type Sent = Rc<RefCell<Vec<Input>>>;

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
    /// Mounts the conversation at its least height's rules, with Latest over its end.
    static SHORT: Cell<bool> = const { Cell::new(false) };
    static PAGE: Cell<Option<ElementRef>> = const { Cell::new(None) };
}

impl Component for App {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (chat, draw, open, told, sent) = FIXTURE.take().expect("one mounted conversation");
        let conversation = Conversation::with_media(chat, Pictures::new(draw), open);
        let active = signal(true);
        spawn(async move {
            while let Ok(tell) = told.recv().await {
                tell(conversation, active);
            }
        });
        let visit = signal(None);
        effect(move || visit.set(Some(Visit::new(Host::Panel(1)))));
        let page = element_ref();
        PAGE.set(Some(page));
        let field = element_ref();
        let rows = content(
            conversation,
            field,
            move || active.get(),
            visit,
            move |_, input| sent.borrow_mut().push(input),
            || {},
            (
                Moves {
                    manage_usage: computed(|| true),
                    pick_model: computed(|| true),
                },
                if SHORT.take() {
                    Room::fixture_short()
                } else {
                    Room::fixture()
                },
                crate::platform::surface_view::HostKind::Panel,
            ),
        )
        .0;
        // It stands for the message box, and takes no room.
        let message_box = view()
            .element_ref(&field)
            .absolute()
            .role(AccessibilityRole::Group)
            .label("Message box");
        view()
            .size_full()
            .flex_col()
            .element_ref(&page)
            .child(rows)
            .child(message_box)
    }
}

pub(in super::super) struct Mounted<T: nsh_core::TextEngine = ApproxTextEngine> {
    pub(in super::super) shell: Shell,
    /// No display frame is drawn, as while no host shows.
    held: bool,
    pub(in super::super) core: Core<T>,
    clock: Clock,
    _time: ClockGuard,
    woken: Arc<AtomicBool>,
    asked: mpsc::Receiver<Asked>,
    tell: async_channel::Sender<Told>,
    pub(in super::super) sent: Sent,
    pub(in super::super) props: HashMap<NodeId, Box<ViewProps>>,
    text: HashMap<NodeId, String>,
    layouts: HashMap<NodeId, nsh_core::TextLayout>,
    pub(in super::super) parents: HashMap<NodeId, NodeId>,
    axes: HashMap<NodeId, bool>,
    content: HashMap<NodeId, Size<Points>>,
    pub(in super::super) images: HashMap<NodeId, [u32; 2]>,
    pub(in super::super) opened: Vec<std::path::PathBuf>,
    pub(in super::super) fills: HashMap<NodeId, u32>,
    applied: HashMap<NodeId, u32>,
    pub(in super::super) offsets: HashMap<NodeId, f32>,
    /// Each time a view was told whether the focus can be on it.
    focusable: Vec<(NodeId, bool)>,
    /// The views the shell moved the focus to.
    pub(in super::super) focused: Vec<NodeId>,
    keys: Option<Arc<Keymap>>,
    /// What the window holds, the lowest first.
    pub(in super::super) layers: Vec<NodeId>,
    #[cfg(windows)]
    selection: Option<nsh_platform_windows::SelectionTest>,
}

impl Mounted {
    /// The conversation of `answers`, oldest first, with its list at the top.
    fn new(answers: &[&str]) -> Self {
        Self::drawing(answers, Some)
    }

    /// The same, with the pictures `switch` leaves on.
    fn drawing(answers: &[&str], switch: fn(Draw) -> Option<Draw>) -> Self {
        let events = (1..).zip(answers).map(|(id, text)| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: None,
            kind: PageEventKind::AssistantText,
            text: (*text).to_owned(),
            cut: false,
            written: false,
        });
        Self::of(events.collect(), switch)
    }

    /// The conversation of `events`, oldest first.
    fn of(events: Vec<PageEvent>, switch: fn(Draw) -> Option<Draw>) -> Self {
        Self::with_media(events, switch, None)
    }

    /// The same, with video pictures supplied by `open`, or off.
    pub(in super::super) fn with_media(
        mut events: Vec<PageEvent>,
        switch: fn(Draw) -> Option<Draw>,
        open: Option<Preview>,
    ) -> Self {
        events.reverse();
        Self::loaded(switch, open, |threads| {
            serve(threads, &events, None);
        })
    }

    /// The conversation whose history `load` reads.
    fn loaded(
        switch: fn(Draw) -> Option<Draw>,
        open: Option<Preview>,
        load: impl FnOnce(&mut Threads),
    ) -> Self {
        let mut mounted = Self::unsettled(ApproxTextEngine, switch, open, load);
        mounted.settle();
        mounted
    }
}

impl<T: nsh_core::TextEngine + 'static> Mounted<T> {
    fn unsettled(
        engine: T,
        switch: fn(Draw) -> Option<Draw>,
        open: Option<Preview>,
        load: impl FnOnce(&mut Threads),
    ) -> Self {
        let mut shell = Shell::new(LinkHandle::detached());
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let chat = shell.chat.clone();
        chat.fixture_update(|threads, runs| {
            runs.settings(MAIN);
            threads.connected();
            threads.show_for(Some(MAIN));
            load(threads);
        });
        chat.fixture_input(&Input::Enter);
        let (ask, asked) = mpsc::channel();
        let draw: Draw = Arc::new(move |source: &str, form, cancel: &Cancel| {
            let (answer, answers) = mpsc::channel();
            let asking = Asked {
                source: source.to_owned(),
                form,
                cancel: cancel.clone(),
                answer,
            };
            ask.send(asking).expect("the test waits");
            answers.recv().unwrap_or(Drawn::Unknown)
        });
        let (tell, told) = async_channel::unbounded();
        let sent = Sent::default();
        FIXTURE.replace(Some((chat, switch(draw), open, told, Rc::clone(&sent))));
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let mut core = Core::new(engine, Size::new(Points(480.0), Points(300.0)));
        let woken = Arc::new(AtomicBool::default());
        let wake = Arc::clone(&woken);
        core.set_task_notify(Arc::new(move || wake.store(true, Ordering::Relaxed)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<App>(|| ()));
        Self {
            shell,
            held: false,
            core,
            clock,
            _time: time,
            woken,
            asked,
            tell,
            sent,
            props: HashMap::new(),
            text: HashMap::new(),
            layouts: HashMap::new(),
            parents: HashMap::new(),
            axes: HashMap::new(),
            content: HashMap::new(),
            images: HashMap::new(),
            opened: Vec::new(),
            fills: HashMap::new(),
            applied: HashMap::new(),
            offsets: HashMap::new(),
            focusable: Vec::new(),
            focused: Vec::new(),
            keys: None,
            layers: Vec::new(),
            #[cfg(windows)]
            selection: None,
        }
    }

    pub(in super::super) fn settle(&mut self) {
        let settled = (0..60).any(|_| self.turn());
        assert!(settled, "the conversation did not settle");
    }

    /// One turn of the shell, and whether there was nothing left to do.
    fn turn(&mut self) -> bool {
        self.woken.store(false, Ordering::Relaxed);
        self.core.run_component_tasks();
        let batch = self.core.commit();
        #[cfg(windows)]
        if let (Some(selection), Some(batch)) = (&self.selection, &batch) {
            selection.mount(batch);
        }
        let mut events = Vec::new();
        self.core.take_events(&mut events);
        if batch.is_none()
            && events.is_empty()
            && (self.held || !self.core.wants_frame())
            && !self.woken.load(Ordering::Relaxed)
        {
            return true;
        }
        for item in batch.into_iter().flat_map(|batch| batch.items) {
            match item {
                MountItem::Create { id, kind } => self.fill(id, kind),
                MountItem::ViewProps { id, props } => {
                    self.focusable.extend(props.focusable.map(|can| (id, can)));
                    self.props.insert(id, props);
                }
                MountItem::ViewStyle { id, style, .. } => {
                    self.fills.insert(id, style.background_color.0);
                }
                MountItem::Insert {
                    child,
                    parent,
                    before,
                } => self.insert(child, parent, before),
                MountItem::Remove { id } => self.layers.retain(|&layer| layer != id),
                MountItem::AccessibilityLabel { id, label } => {
                    if let Some(props) = self.props.get_mut(&id) {
                        props.accessibility.label = label;
                    }
                }
                MountItem::Text {
                    id, text, layout, ..
                } => self.record_text(id, text.text.clone(), layout),
                MountItem::Image { id, source, .. } => {
                    let data = source.and_then(|source| source.data);
                    let (width, height, _) = data.as_ref().and_then(|d| d.rgba()).unwrap();
                    self.images.insert(id, [width, height]);
                }
                MountItem::Keymap(keys) => self.keys = Some(keys),
                MountItem::Command {
                    command: Command::FileRequest { request, .. },
                    ..
                } => {
                    if let nsh_core::file_dialog::FileRequest::OpenPath(path) = *request {
                        self.opened.push(path);
                    }
                }
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => self.focused.push(id),
                MountItem::ScrollConfig { id, horizontal, .. } => {
                    self.axes.insert(id, horizontal);
                }
                MountItem::ScrollContent { id, size } => {
                    self.content.insert(id, size);
                }
                MountItem::ScrollBy { id, dy, .. } => {
                    let y = self.offsets.get(&id).copied().unwrap_or_default() + dy.0;
                    self.scrolled(id, Points(0.0), Points(y));
                }
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { x, y, .. },
                } => self.scrolled(id, x, y),
                MountItem::Delete { id } => self.delete(id),
                _ => {}
            }
        }
        for event in events {
            match event {
                JsEvent::Event(id, kind, payload) => {
                    self.core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => {
                    self.core.component_layout(host, id, &listener, frame);
                }
                _ => {}
            }
        }
        if !self.held && self.core.wants_frame() {
            self.core.run_frame(nsh_core::time::now());
        }
        false
    }

    fn scrolled(&mut self, id: NodeId, x: Points, y: Points) {
        let applied = self.applied.entry(id).or_default();
        *applied += 1;
        self.offsets.insert(id, y.0);
        self.core.set_scroll_offset(id, point(x, y), *applied);
    }

    fn insert(&mut self, child: NodeId, parent: NodeId, before: Option<NodeId>) {
        self.parents.insert(child, parent);
        if parent == ROOT_ID {
            let mut layers = self.layers.iter();
            let at = layers.position(|&layer| Some(layer) == before);
            self.layers.insert(at.unwrap_or(self.layers.len()), child);
        }
    }

    fn delete(&mut self, id: NodeId) {
        self.props.remove(&id);
        self.text.remove(&id);
        self.layouts.remove(&id);
        self.images.remove(&id);
        self.fills.remove(&id);
        self.applied.remove(&id);
        self.layers.retain(|&layer| layer != id);
    }

    fn record_text(&mut self, id: NodeId, text: String, layout: nsh_core::TextLayout) {
        self.text.insert(id, text);
        self.layouts.insert(id, layout);
    }

    /// Makes a dialog as large as its window, as the system does.
    fn fill(&mut self, id: NodeId, kind: ViewKind) {
        if kind == ViewKind::Modal {
            let window = Size::new(Points(480.0), Points(300.0));
            self.core.set_root_size(id, window, EdgeInsets::default());
        }
    }

    /// Lets every card look at where it is.
    pub(in super::super) fn look(&mut self) {
        for _ in 0..3 {
            self.clock
                .advance_to(self.clock.now() + Duration::from_millis(200));
            self.settle();
        }
    }

    /// The drawing asked for next.
    fn next(&mut self) -> Asked {
        self.look();
        self.asked
            .recv_timeout(Duration::from_secs(10))
            .expect("a drawing on screen is asked for")
    }

    /// Whether a drawing is out. Its thread can be slow to ask.
    fn draws(&mut self) -> bool {
        self.ask(|conversation| {
            let Pictures(store) = conversation.pictures;
            store.with(|store| store.running.is_some())
        })
    }

    #[cfg(windows)]
    fn draw_next(&mut self) {
        let asked = self.next();
        self.answer(asked, picture([440, 100], None));
    }

    fn asks_nothing(&mut self) {
        self.look();
        let asked = self.asked.recv_timeout(Duration::from_millis(100));
        assert!(asked.is_err(), "nothing more is drawn");
    }

    /// Answers `asked`, once the shell has taken it in.
    fn answer(&mut self, asked: Asked, drawn: Drawn) {
        self.deliver(asked, drawn);
        self.settle();
    }

    fn deliver(&mut self, asked: Asked, drawn: Drawn) {
        asked.answer.send(drawn).expect("the drawing waits");
        drop(asked);
        let started = Instant::now();
        while !self.woken.load(Ordering::Relaxed) {
            assert!(started.elapsed() < Duration::from_secs(10), "it lands");
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(in super::super) fn tell(
        &mut self,
        tell: impl FnOnce(Conversation, Signal<bool>) + 'static,
    ) {
        self.tell.try_send(Box::new(tell)).expect("it is mounted");
        self.settle();
    }

    pub(in super::super) fn ask<R: 'static>(
        &mut self,
        ask: impl FnOnce(Conversation) -> R + 'static,
    ) -> R {
        let (tell, told) = mpsc::channel();
        self.tell(move |conversation, _| drop(tell.send(ask(conversation))));
        told.recv().expect("it answers at once")
    }

    pub(in super::super) fn scroll_to(&mut self, y: f32) {
        self.tell(|conversation, _| conversation.reading.set(Reading::Paused));
        let list = self.list();
        let applied = self.applied.get(&list).copied().unwrap_or_default();
        self.offsets.insert(list, y);
        self.core
            .set_scroll_offset(list, point(Points(0.0), Points(y)), applied);
        self.settle();
    }

    fn list(&self) -> NodeId {
        let mut nodes = self.props.keys().copied();
        nodes
            .find(|&id| self.core.list_scroll_position(id).is_some())
            .expect("the list")
    }

    /// The color under the one picture shown, as `0xRRGGBB`.
    fn plate(&self) -> u32 {
        let mut images = self.images.keys();
        let (Some(image), None) = (images.next(), images.next()) else {
            panic!("one picture shows");
        };
        self.fills[&self.parents[image]] >> 8
    }

    pub(in super::super) fn says(&self, words: &str) -> bool {
        self.text.values().any(|text| text.contains(words))
    }

    pub(in super::super) fn text_of(&self, words: &str) -> Option<NodeId> {
        let mut text = self.text.iter();
        text.find_map(|(&id, text)| text.contains(words).then_some(id))
    }

    pub(in super::super) fn named(&self, role: AccessibilityRole, name: &str) -> Option<NodeId> {
        self.props.iter().find_map(|(&id, props)| {
            let seen = &props.accessibility;
            (seen.role == role && seen.label.as_deref() == Some(name)).then_some(id)
        })
    }

    pub(in super::super) fn press(&mut self, button: &str) {
        self.tap(button);
        self.settle();
    }

    /// The shell hears what the list said, until it says no more.
    fn hear_list(&mut self) {
        loop {
            let said = self.sent.take();
            if said.is_empty() {
                return;
            }
            for input in said {
                self.shell.chat.fixture_input(&input);
            }
            self.tell(|conversation, _| conversation.changed());
        }
    }

    pub(in super::super) fn key(&mut self, name: &'static str) {
        let mut key = KeyEvent::default();
        key.key = name.into();
        let key = EventPayload::Key(key);
        let list = self.list();
        assert!(self.core.component_event(list, EventKind::KeyDown, &key));
        self.settle();
    }

    /// Esc as the system reports it while something over the chat listens for it.
    pub(in super::super) fn escape(&mut self) {
        let escape = Keystroke::parse("escape", Os::Windows).expect("a key");
        let keys = self.keys.as_ref().expect("a keymap");
        let found = keys.find_at(ROOT_ID, escape, false, true, false).fired();
        let number = PayloadValue::Number(f64::from(found.expect("something takes Esc")));
        let command = EventPayload::Value(number);
        self.core
            .component_event(ROOT_ID, EventKind::KeyCommand, &command);
        self.settle();
    }

    /// One notch of the wheel over the list, down or up, which it hears before anything moves.
    pub(in super::super) fn notch(&mut self, down: f32) {
        let at = point(Points(10.0), Points(10.0));
        let by = WheelDelta::Lines(point(0.0, down));
        let notch = EventPayload::Wheel(WheelEvent::new(at, at, by, Modifiers::default()));
        let list = self.list();
        assert!(self.core.component_event(list, EventKind::Wheel, &notch));
    }

    /// Presses `button` and leaves what follows to the next turns.
    fn tap(&mut self, button: &str) {
        let id = self.button(button).expect("the button shows");
        let press = EventPayload::Press(PressEvent::default());
        assert!(self.core.component_event(id, EventKind::Press, &press));
    }

    /// A click on the middle of `node`, which whatever lies over it takes first.
    fn click(&mut self, node: NodeId) {
        let on = self.core.measure(node).expect("it is laid out");
        let half = |length: Points| Points(length.0 / 2.0);
        self.press_at(point(
            on.page.x + half(on.frame.size.width),
            on.page.y + half(on.frame.size.height),
        ));
    }

    /// A click at `at` in the window.
    fn press_at(&mut self, at: Point<Points>) {
        let press = PressEvent {
            page_position: at,
            ..PressEvent::default()
        };
        self.tell(move |_, _| {
            let page = PAGE.get().expect("the mounted page");
            spawn(async move {
                page.press_at(press).await;
            });
        });
    }

    /// What scrolls the expanded picture across, which is that picture to a screen reader.
    fn larger(&self) -> NodeId {
        let mut named = self.props.iter().filter_map(|(&id, props)| {
            let seen = &props.accessibility;
            let within = seen.label.is_some() && !self.images.contains_key(&id);
            (within && seen.role == AccessibilityRole::Image).then_some(id)
        });
        let (Some(area), None) = (named.next(), named.next()) else {
            panic!("one larger picture");
        };
        area
    }

    /// Whether Tab stops at it, for the arrow keys to move.
    fn moves_by_keys(&self) -> bool {
        self.props[&self.larger()].focus_stop(false)
    }

    /// Where the text holding `words` starts, down the window.
    pub(in super::super) fn top(&self, words: &str) -> f32 {
        let mut text = self.text.iter();
        let (&id, _) = text
            .find(|(_, text)| text.contains(words))
            .expect("the text shows");
        self.core.measure(id).expect("it is laid out").page.y.0
    }

    /// Where the text holding `words` starts.
    fn left(&self, words: &str) -> Points {
        let (&id, _) = self
            .text
            .iter()
            .find(|(_, text)| text.contains(words))
            .expect("the text shows");
        self.core.measure(id).expect("it is laid out").page.x
    }

    /// The highest button reading `label`, which must be a stop for Tab.
    pub(in super::super) fn button(&self, label: &str) -> Option<NodeId> {
        let id = self.buttons(label).first().copied()?;
        assert!(self.props[&id].focus_stop(true), "Tab stops at {label}");
        Some(id)
    }

    /// The buttons reading `label`, highest first.
    pub(in super::super) fn buttons(&self, label: &str) -> Vec<NodeId> {
        let reading = self.text.iter().filter(|(_, text)| *text == label);
        let top = |id: &NodeId| self.core.measure(*id).map_or(f32::MAX, |at| at.page.y.0);
        let mut words: Vec<_> = reading.map(|(&id, _)| id).collect();
        words.sort_by(|a, b| top(a).total_cmp(&top(b)));
        let button = |id: &NodeId| {
            let props = self.props.get(id);
            props.is_some_and(|p| p.accessibility.role == AccessibilityRole::Button)
        };
        let around = |id| std::iter::successors(Some(id), |id| self.parents.get(id).copied());
        let buttons = words.into_iter().map(|id| around(id).find(button));
        buttons.map(|id| id.expect("a button reads it")).collect()
    }
}

/// Answers every read of the history with `events`, newest first, and `next` where more follow, and
/// returns how many reads there were.
pub(in super::super) fn serve(
    threads: &mut Threads,
    events: &[PageEvent],
    next: Option<EventId>,
) -> usize {
    let mut reads = 0;
    for message in threads.requests() {
        if let DataToBrain::PageRequest {
            request,
            page: PageOf::Events { thread, .. } | PageOf::EventsAfter { thread, .. },
        } = message
        {
            let page = DataToShell::Page {
                request,
                thread,
                events: events.to_vec(),
                next,
            };
            threads.receive(page, 1);
            reads += 1;
        }
    }
    reads
}

fn picture(size: [u32; 2], title: Option<&str>) -> Drawn {
    inked(size, title, Ink::Own)
}

fn inked(size: [u32; 2], title: Option<&str>, ink: Ink) -> Drawn {
    let [width, height] = size;
    let rgba = vec![255; bytes_of(size).try_into().unwrap()];
    Drawn::Picture(Shown {
        image: Some(ImageSrc::rgba(width, height, rgba)),
        size,
        title: title.map(str::to_owned),
        ink,
    })
}

fn prose() -> String {
    "A paragraph under the drawing.\n\n".repeat(80)
}

#[test]
fn a_drawing_starts_once_it_is_on_screen_and_its_code_shows_until_it_lands() {
    let mut m = Mounted::new(&[&format!("{}\n\n{}", fenced(SVG), prose())]);
    m.scroll_to(3_000.0);
    m.asks_nothing();

    m.scroll_to(0.0);
    let asked = m.next();
    assert_eq!(asked.source, SVG);
    assert!(asked.form.fit.admits([400, 560]) && !asked.form.fit.admits([480, 1]));
    assert!(m.says("<rect/>"), "the code shows while it waits");
    assert!(m.images.is_empty());
    assert_eq!(m.button("Show code"), None);

    m.answer(asked, picture([40, 20], Some("How it travels")));
    let image = m.named(AccessibilityRole::Image, "How it travels");
    assert_eq!(
        m.images.get(&image.expect("it has its name")),
        Some(&[40, 20])
    );
    assert!(!m.says("<rect/>"));

    assert_eq!(m.left("Show code"), m.left("under the drawing"));

    m.press("Show code");
    assert!(m.says("<rect/>") && m.images.is_empty());
    m.press("Show picture");
    assert!(!m.says("<rect/>") && m.images.len() == 1);

    m.scroll_to(4_000.0);
    m.scroll_to(0.0);
    assert_eq!(m.images.len(), 1, "a picture kept is shown at once");
    m.asks_nothing();
}

#[test]
fn a_hidden_host_asks_for_nothing_until_it_shows() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    m.tell(|_, active| active.set(false));
    m.asks_nothing();
    m.tell(|_, active| active.set(true));
    assert_eq!(m.next().source, SVG);
}

#[test]
fn a_waiting_card_is_laid_out_as_the_code_block_it_stands_for() {
    let answer = format!("Before\n\n{}\n\nAfter", fenced(SVG));
    let laid_out = |switch| {
        let m = Mounted::drawing(&[&answer], switch);
        let place = |(id, text): (&NodeId, &String)| {
            let at = m.core.measure(*id)?;
            Some(format!("{text} {:?} {:?}", at.page, at.frame.size))
        };
        let mut lines: Vec<_> = m.text.iter().filter_map(place).collect();
        lines.sort_unstable();
        lines
    };
    let off = laid_out(|_| None);
    assert!(off.iter().any(|line| line.starts_with("Copy ")));
    assert_eq!(laid_out(Some), off);
}

#[test]
fn a_picture_without_a_title_is_named_diagram() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, picture([40, 20], None));
    assert!(m.named(AccessibilityRole::Image, "Diagram").is_some());
}

#[test]
fn a_refused_drawing_stays_code_and_is_not_asked_for_again() {
    let mut m = Mounted::new(&[&format!("{}\n\n{}", fenced(SVG), prose())]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, Drawn::Refused);
    assert!(m.says("<rect/>") && m.images.is_empty());
    assert_eq!(m.button("Show code"), None);
    m.scroll_to(4_000.0);
    m.scroll_to(0.0);
    m.asks_nothing();
}

#[test]
fn a_drawing_that_learned_nothing_is_asked_for_again() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, Drawn::Unknown);
    assert!(m.says("<rect/>"));
    let asked = m.next();
    m.answer(asked, picture([40, 20], None));
    assert_eq!(m.images.len(), 1);
}

#[test]
fn only_a_closed_diagram_is_drawn() {
    let svg = format!("```svg\n{SVG}\n");
    let chart = format!("```mermaid\n{CHART}\n");
    let mut m = Mounted::new(&[&chart, &svg]);
    m.asks_nothing();
    assert!(m.says("A --> B") && m.says("<rect/>"), "both show as code");
}

#[test]
fn a_chart_is_drawn_again_when_the_look_changes_and_keeps_its_picture_until_then() {
    let mut m = Mounted::new(&[&charted(CHART)]);
    m.core.set_appearance(Appearance::Light);
    m.settle();
    let day = m.next();
    assert_eq!((day.source.as_str(), day.form.ink), (CHART, Ink::Day));
    m.answer(day, inked([40, 20], None, Ink::Day));
    let [day, dusk_plate] = [Theme::light(), Theme::default()].map(|theme| theme.surface.get());
    assert_eq!(m.plate(), day);

    m.core.set_appearance(Appearance::Dark);
    let dusk = m.next();
    assert_eq!(dusk.form.ink, Ink::Dusk);
    assert_eq!(m.images.len(), 1, "the Day picture stays");
    assert_eq!(m.plate(), day, "on the plate it is read on");
    m.answer(dusk, inked([40, 30], None, Ink::Dusk));
    assert!(m.images.values().eq(&[[40, 30]]));
    assert_eq!(m.plate(), dusk_plate);

    m.core.set_appearance(Appearance::Light);
    m.asks_nothing();
    assert!(m.images.values().eq(&[[40, 20]]), "both are kept");
    assert_eq!(m.plate(), day);
}

#[test]
fn the_same_text_in_the_other_language_is_another_diagram() {
    for (first, second) in [(Ink::Own, Ink::Day), (Ink::Day, Ink::Own)] {
        let fence = |ink| match ink {
            Ink::Own => fenced(CHART),
            _ => charted(CHART),
        };
        let kind = |ink| match ink {
            Ink::Own => Kind::Svg,
            _ => Kind::Mermaid,
        };
        for refused in [false, true] {
            let mut m = Mounted::new(&[
                &format!("{}\n\n{}", fence(first), prose()),
                &format!("Below\n\n{}", fence(second)),
            ]);
            m.core.set_appearance(Appearance::Light);
            m.scroll_to(0.0);
            let asked = m.next();
            assert_eq!(asked.form.ink, first);
            let drawn = if refused {
                Drawn::Refused
            } else {
                inked([40, 20], None, first)
            };
            m.answer(asked, drawn);
            let other = Written {
                kind: kind(second),
                text: CHART.into(),
            };
            let shown = m.ask(move |c| c.pictures.shown(&other, None).is_some());
            assert!(!shown, "not even before its card has a size");

            m.core
                .set_viewport(Size::new(Points(480.0), Points(10_000.0)));
            m.settle();
            let asked = m.next();
            assert_eq!(asked.form.ink, second, "{first:?} refused: {refused}");
            let before = usize::from(!refused);
            assert_eq!(m.images.len(), before);
            assert!(m.says("A --> B"), "the other one is code until it lands");
            m.answer(asked, inked([40, 30], None, second));
            assert_eq!(m.images.len(), before + 1);
        }
    }
}

#[test]
fn an_svg_keeps_its_picture_in_either_look() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    m.core.set_appearance(Appearance::Light);
    let asked = m.next();
    assert_eq!(asked.form.ink, Ink::Own);
    m.answer(asked, picture([40, 20], None));
    m.core.set_appearance(Appearance::Dark);
    m.asks_nothing();
}

#[test]
fn drawings_go_one_at_a_time() {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let first = m.next();
    m.asks_nothing();
    let source = first.source.clone();
    m.answer(first, picture([40, 20], None));
    let second = m.next();
    assert_ne!(second.source, source);
    m.answer(second, picture([50, 20], None));
    assert_eq!(m.images.len(), 2);
}

/// Two answers, one drawn and shown and one still being drawn, in a conversation no host shows.
fn hidden() -> (Mounted, Asked) {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let first = m.next();
    m.answer(first, picture([40, 20], None));
    let out = m.next();
    assert_eq!(m.images.len(), 1);
    m.shell.chat.fixture_input(&Input::Leave);
    m.tell(|_, active| active.set(false));
    (m, out)
}

/// Lets the shell hear `event`, and the view what the shell's pump would post of it.
pub(in super::super) fn hear(m: &mut Mounted, event: LinkEvent) {
    m.held = true;
    m.shell.chat.take_change();
    let _ = m.shell.apply(event);
    assert!(m.shell.chat.take_change(), "a hidden view is told too");
    m.tell(|conversation, _| conversation.changed());
}

/// Checks that nothing from before is left, `out`'s late picture included, though no frame has
/// been drawn since.
fn forgotten(m: &mut Mounted, out: Asked) {
    let keeps = |m: &mut Mounted| {
        m.ask(|conversation| {
            let Pictures(store) = conversation.pictures;
            store.with(|store| (store.kept.len(), store.cards.len()))
        })
    };
    assert_eq!(keeps(m), (0, 0), "no picture, and no mounted source");
    assert!(m.images.is_empty() && !m.says("<rect/>"));
    let labels = |m: &Mounted| {
        let labels = m.props.values();
        let labels = labels.filter_map(|props| props.accessibility.label.clone());
        labels.collect::<Vec<_>>().join("\n")
    };
    assert!(!labels(m).contains("<rect/>") && !labels(m).contains("Diagram"));
    assert!(out.cancel.cancelled(), "the worker is ended");
    m.answer(out, picture([50, 20], None));
    assert_eq!(keeps(m), (0, 0), "a late picture is thrown away");
    assert!(m.images.is_empty());
}

#[test]
fn a_cleared_chat_keeps_no_picture_even_while_hidden() {
    let (mut m, out) = hidden();
    m.shell.chat.fixture_update(|_, runs| {
        assert_eq!(runs.confirm_clear_main_chat(|_| true), Ok(()));
    });
    let cleared = LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: MAIN,
        outcome: ClearChatOutcome::CleanupPending { last_run: None },
    };
    hear(&mut m, cleared);
    forgotten(&mut m, out);
}

#[test]
fn an_erase_keeps_no_picture_even_while_hidden() {
    let (mut m, out) = hidden();
    let erasing = LinkEvent::ProfileErase {
        generation: 1,
        request: None,
        state: EraseState::Erasing,
        maintenance: true,
    };
    hear(&mut m, erasing);
    forgotten(&mut m, out);
}

#[test]
fn erase_drops_a_late_drawing_and_starts_nothing_until_refused() {
    use kumochi_shell_core::runs::{EraseStatus, Refusal};

    let mut m = Mounted::new(&[&fenced(SVG)]);
    let out = m.next();
    m.tell(|conversation, _| conversation.erase_status(EraseStatus::Requesting));
    assert!(out.cancel.cancelled());
    m.answer(out, picture([40, 20], None));
    assert!(m.images.is_empty());
    m.asks_nothing();
    m.tell(|conversation, _| conversation.erase_status(EraseStatus::Refused(Refusal::Busy)));
    let again = m.next();
    m.answer(again, picture([40, 20], None));
    assert_eq!(m.images.len(), 1);
}

#[test]
fn erase_keeps_drawings_paused_through_the_restart_screen() {
    use crate::platform::app::picture_screen;
    use crate::platform::erase::Screen;
    use kumochi_shell_core::link::LinkState;
    use kumochi_shell_core::runs::EraseStatus;
    use nsh_core::element::desktop::{open_window, window};
    use nsh_core::element::{Environment, pick_paths_for};
    use nsh_core::file_dialog::FileDialog;

    let mut m = Mounted::new(&[&fenced(SVG)]);
    m.core.set_environment(Environment {
        os: Os::MacOs,
        file_requests: true,
        ..Environment::default()
    });
    m.core.mount_opened_windows();
    let host = m.ask(|_| open_window(window().content(view)).unwrap());
    let out = m.next();
    m.tell(move |conversation, _| {
        let pick = pick_paths_for(&host, FileDialog::new(), false);
        let control = pick.control();
        assert!(!control.retired());
        let requesting = Screen {
            status: EraseStatus::Requesting,
            link: LinkState::Connected,
            ..Screen::default()
        };
        picture_screen(&requesting, &mut Some(control.clone()), conversation);
        assert!(control.revoked() && control.retired());
    });
    assert!(out.cancel.cancelled());
    m.answer(out, picture([40, 20], None));
    m.tell(|conversation, _| {
        let restarting = Screen {
            status: EraseStatus::Offline,
            link: LinkState::Restarting,
            ..Screen::default()
        };
        picture_screen(&restarting, &mut None, conversation);
    });
    m.asks_nothing();
}

#[test]
fn a_drawing_cancelled_by_leaving_never_lands_on_coming_back() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let out = m.next();
    m.tell(|conversation, _| {
        let here = conversation.chat.with(|chat| chat.stretch());
        assert!(conversation.pictures.follow((here.0, Some(ThreadId(9)))));
        assert!(conversation.pictures.follow(here));
    });
    assert!(out.cancel.cancelled());
    m.answer(out, picture([40, 20], None));
    assert!(m.images.is_empty());
    let again = m.next();
    m.answer(again, picture([40, 20], None));
    assert_eq!(m.images.len(), 1);
}

#[test]
fn hiding_the_host_starts_no_drawing_after_the_one_out() {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let out = m.next();
    m.look();
    m.tell(|_, active| active.set(false));
    m.answer(out, picture([40, 20], None));
    m.asks_nothing();
    m.tell(|_, active| active.set(true));
    let second = m.next();
    m.answer(second, picture([50, 20], None));
    assert_eq!(m.images.len(), 2);
}

#[test]
fn a_worker_that_stays_busy_is_tried_three_times() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    for _ in 0..3 {
        let asked = m.next();
        m.answer(asked, Drawn::Unknown);
    }
    m.asks_nothing();
    assert!(m.says("<rect/>"));
}

#[test]
fn an_answers_first_two_svgs_are_drawn_however_work_splits_it() {
    let svg = |n: u64| format!("<svg viewBox=\"0 0 4{n} 20\"><rect/></svg>");
    let said = |id, run, text: String| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run: Some(RunId(run)),
        kind: PageEventKind::AssistantText,
        text,
        cut: false,
        written: false,
    };
    let work = |id| PageEvent {
        kind: PageEventKind::ToolCall {
            call: 0,
            tool: Tool::Draw,
            outcome: CallOutcome::Done,
        },
        ..said(id, 1, String::new())
    };
    let mut m = Mounted::of(
        vec![
            said(1, 1, fenced(&svg(1))),
            work(2),
            said(3, 1, fenced("<svg><script/></svg>")),
            work(4),
            said(5, 1, fenced(&svg(5))),
            said(6, 2, fenced(&svg(6))),
        ],
        Some,
    );
    m.core
        .set_viewport(Size::new(Points(480.0), Points(1_200.0)));
    m.settle();
    let mut asked = Vec::new();
    for _ in 0..3 {
        let next = m.next();
        asked.push(next.source.clone());
        m.answer(next, Drawn::Refused);
    }
    m.asks_nothing();
    asked.sort_unstable();
    assert_eq!(
        asked,
        [svg(1), svg(6), "<svg><script/></svg>".to_owned()],
        "a refused one counts, and the next answer counts its own"
    );
}

#[cfg(windows)]
fn streaming(answer: &str) -> Mounted<nsh_platform_windows::DWriteTextEngine> {
    let mut m = Mounted::unsettled(
        nsh_platform_windows::DWriteTextEngine::default(),
        Some,
        None,
        |threads| {
            let ask = PageEvent {
                id: EventId(1),
                created_ms: 0,
                run: None,
                kind: PageEventKind::User,
                text: "Tea".to_owned(),
                cut: false,
                written: true,
            };
            serve(threads, &[ask], None);
        },
    );
    let size = Size::new(Points(680.0), Points(600.0));
    m.selection = Some(nsh_platform_windows::SelectionTest::new(size));
    m.core.set_viewport(size);
    m.settle();
    m.shell.chat.fixture_update(|_, runs| {
        let run = RunId(7);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        let delta = answer.to_owned().into();
        runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
    });
    m.tell(|conversation, _| conversation.changed());
    m.look();
    m
}

#[cfg(windows)]
fn selecting(answer: &str) -> Mounted<nsh_platform_windows::DWriteTextEngine> {
    let m = streaming(answer);
    let native = m.selection.as_ref().unwrap();
    native.down(m.left("kettle").0 + 2.0, m.top("kettle") + 9.0);
    native.drag(m.left("warm").0 + 72.0, m.top("warm") + 9.0);
    m
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_paused_line_in_one_open_paragraph_stays_put_at_done() {
    use crate::platform::TextEngine;

    let words = "still boiling with the lid on ".repeat(17);
    let ordinary = "Start by **warming the cup** with hot water, then empty it. For a lighter brew, use **fresh water** and change `steep_minutes` to three. Check the [tea guide](https://example.org) for the amount of leaf. ";
    let dense = "Some **warm** words with `code` and [tea](https://example.org). ";
    for (kind, above) in [
        ("plain", words.clone()),
        ("switch", words.clone()),
        (
            "bullet",
            format!("- {}", "still boiling with the lid on ".repeat(12)),
        ),
        (
            "numbered",
            format!(
                "1. First\n2. {}",
                "still boiling with the lid on ".repeat(12)
            ),
        ),
        ("complete", format!("**{words}end**")),
        ("unfinished", format!("**{words}")),
        (
            "ordinary",
            format!(
                "{ordinary}{}",
                "Let the water cool a little before pouring it over the leaves. ".repeat(5)
            ),
        ),
        ("dense", dense.repeat(16)),
    ] {
        for width in [420.0, 480.0, 575.0, 680.0] {
            let mut m = Mounted::unsettled(TextEngine::default(), Some, None, |threads| {
                let ask = PageEvent {
                    id: EventId(1),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::User,
                    text: "Tea".to_owned(),
                    cut: false,
                    written: true,
                };
                serve(threads, &[ask], None);
            });
            m.core.set_viewport(Size::new(Points(width), Points(500.0)));
            m.settle();
            let mut body = format!("{above}\nKettle\n{}End.", "Cold water.\n".repeat(40));
            if matches!(kind, "bullet" | "numbered") {
                body = format!("{above}Kettle {}End.", "Cold water.\n".repeat(40));
            }
            if kind == "ordinary" {
                body.truncate(1000);
            } else if kind == "dense" {
                body.push_str(&"word ".repeat(120));
                body.truncate(2048);
            }
            m.shell.chat.fixture_update(|_, runs| {
                let run = RunId(7);
                runs.apply_state(run, MAIN, Phase::Answering, None);
                runs.apply_data(
                    DataToShell::AssistantText {
                        run,
                        delta: body.into(),
                    },
                    1,
                );
            });
            m.tell(|conversation, _| conversation.changed());
            m.look();
            check_paused_line(&mut m, kind, width);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn check_paused_line(m: &mut Mounted<crate::platform::TextEngine>, kind: &str, width: f32) {
    use crate::platform::TextEngine;
    use nsh_core::TextEngine as _;

    let line = |m: &Mounted<TextEngine>| {
        let id = m.text_of("Kettle").expect("the paragraph");
        let text = &m.text[&id];
        let utf =
            u32::try_from(text[..text.find("Kettle").unwrap()].encode_utf16().count()).unwrap();
        let lines = TextEngine::default().lines(&m.layouts[&id]);
        let i = lines
            .iter()
            .position(|l| l.start <= utf && l.end > utf)
            .expect("the line");
        let view = m.core.measure(id).unwrap();
        let top = view.page.y.0 - m.core.measure(m.list()).unwrap().page.y.0;
        (top + lines[i].y.0, lines[i + 1].y.0 - lines[i].y.0)
    };
    m.scroll_to(0.0);
    m.scroll_to(line(m).0 - 5.0);
    let before = line(m);
    assert!((before.0 - 5.0).abs() < 1.0, "{before:?}");
    let append = |m: &mut Mounted<TextEngine>, delta: &str| {
        m.shell.chat.fixture_update(|_, runs| {
            runs.apply_data(
                DataToShell::AssistantText {
                    run: RunId(7),
                    delta: delta.into(),
                },
                1,
            );
        });
        m.tell(|conversation, _| conversation.changed());
    };
    if matches!(kind, "switch" | "bullet" | "numbered") {
        for delta in [" and **bo", "ld** then `code`", " and `a | b`"] {
            append(m, delta);
            assert!(!m.says("**"));
            let now = line(m);
            assert!(
                (before.0 - now.0).abs() < 1.0,
                "{kind}, {width}: {before:?} to {now:?}"
            );
        }
    }
    let before = if matches!(kind, "bullet" | "numbered") {
        append(
            m,
            if kind == "bullet" {
                "\n- Next"
            } else {
                "\n3. Next"
            },
        );
        let closed = line(m);
        assert!(
            (before.0 - closed.0).abs() <= before.1 + 1.0,
            "{kind}, {width}: {before:?} to {closed:?}"
        );
        closed
    } else {
        before
    };
    if kind == "dense" {
        assert!(!m.says("**"));
        append(m, "t");
        assert!(m.says("**"));
    }
    m.shell.chat.fixture_update(|_, runs| {
        runs.apply_state(RunId(7), MAIN, Phase::Done, None);
    });
    m.tell(|conversation, _| conversation.changed());
    let after = line(m);
    let allowed = if kind == "unfinished" { before.1 } else { 0.0 };
    assert!(
        (before.0 - after.0).abs() <= allowed + 1.0,
        "{kind}, {width}: {before:?} to {after:?}"
    );
}

#[cfg(windows)]
fn finish_selection(m: &mut Mounted<nsh_platform_windows::DWriteTextEngine>) {
    m.shell.chat.fixture_update(|_, runs| {
        runs.apply_state(RunId(7), MAIN, Phase::Done, None);
    });
    m.tell(|conversation, _| conversation.changed());
}

#[cfg(windows)]
#[test]
fn shift_moves_the_dragged_end_of_an_answer_selection() {
    use nsh_core::keymap::Key;

    let mut m = streaming("First\n\nSecond\n\nThird");
    finish_selection(&mut m);
    let native = m.selection.as_ref().unwrap();
    let id = NodeId::MAX;
    native.mount(&nsh_core::MountBatch {
        items: vec![
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent: m.named(AccessibilityRole::Group, "Message box").unwrap(),
                child: id,
                before: None,
            },
            MountItem::Command {
                id,
                command: Command::Focus,
            },
        ],
    });
    assert!(native.field_focused());
    let x = m.left("Second").0;
    let y = m.top("Second") + 9.0;
    native.down(x + 150.0, y);
    assert!(!native.field_focused());
    native.drag(x, y);
    native.up();
    assert_eq!(native.selected(), "Second");
    for (key, ctrl, expected) in [
        (Key::Right, false, "econd"),
        (Key::Left, false, "Second"),
        (Key::Down, false, ""),
        (Key::Up, false, "Second"),
        (Key::End, false, ""),
        (Key::Home, false, "Second"),
        (Key::End, true, "Third"),
        (Key::Home, true, "First\n\nSecond"),
    ] {
        assert!(native.shift(key, ctrl));
        assert_eq!(native.selected(), expected, "{key:?}, ctrl={ctrl}");
    }
}

#[cfg(windows)]
#[test]
fn a_hidden_answer_does_not_take_shift_arrows() {
    let m = selecting("The kettle is warm on the shelf.");
    let native = m.selection.as_ref().unwrap();
    native.up();
    let before = native.selected();
    assert!(before.contains("kettle"));
    native.mount(&nsh_core::MountBatch {
        items: vec![MountItem::ViewStyle {
            id: m.list(),
            style: Box::new(nsh_core::ViewStyle {
                hidden: true,
                ..Default::default()
            }),
        }],
    });
    let handled = native.shift(nsh_core::keymap::Key::Right, false);
    assert_eq!(native.selected(), before);
    assert!(!handled);
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_a_drag_touching_a_paragraph_edge_or_the_caret() {
    for (from, start, to, end, expected, ending) in [
        ("First", 200.0, "Second", 200.0, "Second", ""),
        ("First", 0.0, "Second", 0.0, "First", ""),
        ("Third", 200.0, "Second", 0.0, "Third", ""),
        ("Second", 0.0, "Third", 200.0, "Third", "\n"),
    ] {
        let mut m = streaming(&format!(
            "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.{ending}"
        ));
        let native = m.selection.as_ref().unwrap();
        native.down(m.left(from).0 + start, m.top(from) + 9.0);
        let down = if ending.is_empty() { 9.0 } else { 60.0 };
        native.drag(m.left(to).0 + end, m.top(to) + down);
        native.up();
        let before = native.selected();
        assert!(before.contains(expected), "{from}: {before:?}");
        finish_selection(&mut m);
        assert_eq!(
            m.selection.as_ref().unwrap().selected(),
            before.strip_suffix(ending).unwrap_or(&before),
            "{from}"
        );
    }
}

#[test]
fn a_wide_table_leaves_the_vertical_wheel_to_chat() {
    let row = "| Column ".repeat(20);
    let table = format!("{row}|\n{}|\n{row}|", "|---".repeat(20));
    let m = Mounted::new(&[&"Earlier words ".repeat(300), &table]);
    let views: Vec<_> = std::iter::successors(m.text_of("Column"), |id| m.parents.get(id).copied())
        .filter(|id| m.axes.contains_key(id))
        .collect();
    let list = m.list();
    let table = views[0];
    assert_ne!(table, list);
    let target = |dx, dy| {
        nsh_core::input::scroll_target(
            views.clone(),
            Points(dx),
            Points(dy),
            |id| m.axes.get(id).copied(),
            |id| {
                let frame = m.core.measure(*id).unwrap().frame.size;
                let size = m.content[id];
                if m.axes[id] {
                    size.width > frame.width
                } else {
                    size.height > frame.height
                }
            },
        )
    };
    assert_eq!(target(20.0, 0.0), Some(table));
    assert_eq!(target(0.0, -20.0), Some(list));
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_only_the_selected_words_across_a_code_chip() {
    let mut m = streaming("| Drink | Cost |\n|---|---:|\n| A `warm` kettle | 17 |\n\nAfter it.");
    let native = m.selection.as_ref().unwrap();
    native.down(m.left("Drink").0 + 1.0, m.top("Drink") + 9.0);
    native.drag(m.left("17").0 + 45.0, m.top("17") + 9.0);
    native.up();
    let expected = "Drink\tCost\nA warm kettle\t17";
    assert_eq!(native.selected(), expected);
    finish_selection(&mut m);
    assert_eq!(m.selection.as_ref().unwrap().selected(), expected);
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_a_drag_across_an_empty_table_cell() {
    let mut m = streaming("| Name | Note |\n|---|---|\n| one | | \n| two | three |\n\nAfter it.");
    let native = m.selection.as_ref().unwrap();
    native.down(m.left("Name").0 + 1.0, m.top("Name") + 9.0);
    native.drag(m.left("three").0 + 60.0, m.top("three") + 9.0);
    native.up();
    let before = native.selected();
    assert!(
        before.contains("one") && before.contains("three"),
        "{before:?}"
    );
    finish_selection(&mut m);
    assert_eq!(m.selection.as_ref().unwrap().selected(), before);
}

#[cfg(windows)]
#[test]
fn selecting_a_finished_answer_omits_its_loaded_preview() {
    const LINK: &str = "https://start.example/guide";
    let mut m = streaming(&format!("Read [the guide]({LINK}) today."));
    finish_selection(&mut m);
    m.shell.chat.fixture_preview(
        RowKey::Answer(RunId(7)),
        LINK,
        crate::platform::shell::chat::PreviewShown::Loaded(
            kumochi_protocol::preview::PreviewText {
                title: Some("The guide".into()),
                description: Some("How to start.".into()),
                host: Some("start.example".into()),
            },
        ),
    );
    m.tell(|conversation, _| conversation.changed());
    assert!(m.says("How to start."));
    let native = m.selection.as_ref().unwrap();
    native.mount(&nsh_core::MountBatch {
        items: vec![MountItem::Command {
            id: m.text_of("Read the guide").unwrap(),
            command: Command::SelectAll,
        }],
    });
    assert_eq!(native.selected(), "Read the guide today.");
}

#[cfg(windows)]
#[test]
fn a_selection_keeps_its_words_when_new_blocks_move_to_the_append_cursor() {
    use nsh_core::keymap::Key;

    for (lead, shown, gap) in [("", "", "\n\n"), ("- ", "• ", "\n")] {
        let mut m = streaming(&format!("{lead}**warm** tea"));
        let native = m.selection.as_ref().unwrap();
        let x = m.left("warm").0;
        let y = m.top("warm") + 9.0;
        native.down(x + 1.0, y);
        native.drag(x + 175.0, y);
        native.up();
        let before = native.selected();
        assert_eq!(before, format!("{shown}warm tea"));
        let id = m.text_of("warm").unwrap();
        let area = std::iter::successors(Some(id), |n| m.parents.get(n).copied())
            .filter(|n| m.props.get(n).is_some_and(|p| p.selectable_view))
            .last()
            .unwrap();
        let select = |m: &mut Mounted<nsh_platform_windows::DWriteTextEngine>, words: &str| {
            assert!(m.core.component_event(
                area,
                EventKind::SelectionChange,
                &EventPayload::Map(vec![
                    ("text", PayloadValue::Str(words.into())),
                    ("dragging", PayloadValue::Bool(false)),
                ])
            ));
            m.settle();
        };
        let append = |m: &mut Mounted<nsh_platform_windows::DWriteTextEngine>, delta: &str| {
            m.shell.chat.fixture_update(|_, runs| {
                runs.apply_data(
                    DataToShell::AssistantText {
                        run: RunId(7),
                        delta: delta.into(),
                    },
                    1,
                );
            });
            m.tell(|conversation, _| conversation.changed());
        };
        select(&mut m, &before);
        let fill = "more ".repeat(420);
        append(&mut m, &format!(" {fill}end{gap}{lead}**fresh**"));
        let tail = m.text_of("fresh").unwrap();
        assert_ne!(id, tail, "new blocks have their own append cursor");
        assert!(
            m.props[&tail]
                .native_id
                .as_deref()
                .unwrap()
                .starts_with("nsh:append:")
        );
        assert!(
            std::iter::successors(Some(tail), |n| m.parents.get(n).copied()).any(|n| n == area)
        );
        let frozen = m.text[&id].clone();
        append(&mut m, " water");
        assert_eq!(m.text_of("warm"), Some(id));
        assert_eq!(m.text_of("fresh"), Some(tail));
        assert_eq!(frozen, format!("{before} {fill}end"));
        assert_eq!(m.text[&id], frozen);
        assert_eq!(m.text[&tail], format!("{lead}**fresh** water\u{fffc}"));
        let native = m.selection.as_ref().unwrap();
        assert_eq!(native.selected(), before);
        assert!(native.shift(Key::End, true));
        let all = format!("{frozen}{gap}{lead}**fresh** water");
        assert_eq!(native.selected(), all);
        assert!(native.shift(Key::Left, false));
        assert_ne!(native.selected(), all);
        native.mount(&nsh_core::MountBatch {
            items: vec![MountItem::Command {
                id,
                command: Command::SelectAll,
            }],
        });
        assert_eq!(native.selected(), all);
        select(&mut m, "");
        assert_eq!(
            m.text[&m.text_of("fresh").unwrap()],
            format!("{shown}fresh water\u{fffc}")
        );
        let caught = m
            .text
            .iter()
            .filter(|(n, _)| {
                std::iter::successors(Some(**n), |n| m.parents.get(n).copied()).any(|n| n == area)
            })
            .map(|(_, s)| s.as_str())
            .collect::<String>();
        for part in ["warm", "end", "fresh", "water", "\u{fffc}"] {
            assert_eq!(caught.matches(part).count(), 1, "{part}");
        }
    }
}

#[cfg(windows)]
#[test]
fn a_selected_bold_run_never_turns_into_other_words_at_done() {
    for closer in ["**", ""] {
        let mut m = streaming("**kettle 🫖 kettle");
        let native = m.selection.as_ref().unwrap();
        let x = m.left("kettle").0;
        let y = m.top("kettle") + 9.0;
        native.down(x + 240.0, y);
        native.drag(x, y);
        native.up();
        let before = native.selected();
        assert_eq!(before, "kettle 🫖 kettle");
        let text = m.text_of("kettle").unwrap();
        let area = std::iter::successors(Some(text), |id| m.parents.get(id).copied())
            .filter(|id| m.props.get(id).is_some_and(|p| p.selectable_view))
            .last()
            .unwrap();
        assert!(m.core.component_event(
            area,
            EventKind::SelectionChange,
            &EventPayload::Map(vec![("text", PayloadValue::Str(before.clone()))])
        ));
        m.shell.chat.fixture_update(|_, runs| {
            let delta = format!("{closer}\n\nOne more kettle").into();
            runs.apply_data(
                DataToShell::AssistantText {
                    run: RunId(7),
                    delta,
                },
                1,
            );
        });
        m.tell(|conversation, _| conversation.changed());
        m.look();
        assert_eq!(m.text_of("One more"), Some(text));
        assert_eq!(m.top("kettle") + 9.0, y);
        assert_eq!(m.selection.as_ref().unwrap().selected(), before);
        finish_selection(&mut m);
        let after = m.selection.as_ref().unwrap().selected();
        assert!(after == before || (closer.is_empty() && after.is_empty()));
    }
}

#[cfg(windows)]
#[test]
fn dragging_back_from_the_writing_caret_leaves_new_words_out() {
    let mut m = streaming("The kettle is on the shelf.\n\nThe cup is warm.");
    let native = m.selection.as_ref().unwrap();
    native.down(m.left("cup").0 + 200.0, m.top("cup") + 9.0);
    native.drag(m.left("kettle").0, m.top("kettle") + 9.0);
    native.up();
    let before = native.selected();
    assert!(before.contains("kettle") && before.ends_with("warm."));
    m.shell.chat.fixture_update(|_, runs| {
        let run = RunId(7);
        let delta = " Ready.".into();
        runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
    });
    m.tell(|conversation, _| conversation.changed());
    assert!(m.text_of("Ready.").is_some());
    assert_eq!(m.selection.as_ref().unwrap().selected(), before);
    finish_selection(&mut m);
    assert_eq!(m.selection.as_ref().unwrap().selected(), before);
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_dragging_from_the_same_anchor() {
    let mut m = selecting("The kettle is warm on the shelf.");
    let before = m.selection.as_ref().unwrap().selected();
    assert!(before.contains("kettle"), "{before:?}");
    finish_selection(&mut m);
    let native = m.selection.as_ref().unwrap();
    assert_eq!(native.selected(), before);
    native.drag(m.left("warm").0 + 300.0, m.top("warm") + 9.0);
    native.up();
    assert!(native.selected().ends_with("shelf."));
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_the_selected_words_before_a_diagram() {
    let mut m = selecting(&format!(
        "The kettle is on the shelf.\n\n{}\n\nThe cup is warm.",
        charted(CHART)
    ));
    let native = m.selection.as_ref().unwrap();
    native.up();
    let before = native.selected();
    assert!(
        before.contains("flowchart") && before.contains("cup"),
        "{before:?}"
    );
    finish_selection(&mut m);
    assert_eq!(m.selection.as_ref().unwrap().selected(), before);
    m.draw_next();
    assert_eq!(m.images.len(), 1);
    assert_eq!(
        m.selection.as_ref().unwrap().selected(),
        before.lines().next().unwrap()
    );
}

#[cfg(windows)]
#[test]
fn a_finished_answer_keeps_a_selection_after_a_list_and_a_changing_diagram() {
    let mut m = selecting(&format!(
        "- Tea\n- Water\n\n{}\n\nThe kettle is warm.",
        charted(CHART)
    ));
    let native = m.selection.as_ref().unwrap();
    native.up();
    let before = native.selected();
    assert!(before.contains("kettle"));
    finish_selection(&mut m);
    m.draw_next();
    assert_eq!(m.images.len(), 1);
    assert_eq!(m.selection.as_ref().unwrap().selected(), before);
}

#[test]
fn an_answer_just_written_counts_its_svgs_once_history_takes_its_rows() {
    let run = RunId(7);
    let svgs = ["40", "50", "60"].map(|wide| SVG.replace("40", wide));
    let mut m = Mounted::new(&["Earlier"]);
    m.core
        .set_viewport(Size::new(Points(480.0), Points(1_200.0)));
    m.tell(|_, active| active.set(false));
    let parts = svgs.clone().map(|svg| fenced(&svg));
    let texts = parts.clone();
    m.shell.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for (call, text) in (0..).zip(texts) {
            let tool = Tool::Draw;
            let outcome = CallOutcome::Done;
            for work in [
                Work::CallStarted { call, tool },
                Work::CallEnded { call, outcome },
            ] {
                runs.apply_data(DataToShell::Work { run, work }, 1);
            }
            let delta = text.into();
            runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
        }
    });
    m.tell(|conversation, _| conversation.changed());
    m.shell.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        runs.apply_data(DataToShell::RunEnd { run }, 1);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let event = |id, kind, text| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: Some(run),
            kind,
            text,
            cut: false,
            written: false,
        };
        let mut events = Vec::new();
        for (n, text) in (0..).zip(parts) {
            let call = PageEventKind::ToolCall {
                call: n,
                tool: Tool::Draw,
                outcome: CallOutcome::Done,
            };
            let id = u64::from(n) * 2 + 2;
            events.insert(0, event(id, call, String::new()));
            events.insert(0, event(id + 1, PageEventKind::AssistantText, text));
        }
        serve(threads, &events, None);
    });
    m.tell(|conversation, _| conversation.changed());
    let live = m.ask(|conversation| conversation.page.with(|page| page.alias.is_some()));
    assert!(live, "the list keeps the live rows' keys");
    m.tell(|_, active| active.set(true));
    let mut asked = Vec::new();
    for _ in 0..2 {
        let next = m.next();
        asked.push(next.source.clone());
        m.answer(next, Drawn::Refused);
    }
    m.asks_nothing();
    asked.sort_unstable();
    assert_eq!(asked, svgs[..2]);
}

#[test]
fn a_reader_hears_a_picture_by_its_name_and_its_code_once_shown() {
    let mut m = Mounted::new(&[&format!("Before\n\n{}\n\nAfter", fenced(SVG))]);
    let heard = |m: &Mounted| {
        let labels = m.props.values().filter_map(|props| {
            let label = props.accessibility.label.as_deref()?;
            label.contains("Before").then(|| label.to_owned())
        });
        let [label] = labels.collect::<Vec<_>>().try_into().expect("one message");
        label
    };
    let code = format!("Kumo: Before\n\n{SVG}\n\nAfter");
    let asked = m.next();
    assert_eq!(heard(&m), code);
    m.answer(asked, picture([40, 20], Some("How it travels")));
    assert_eq!(heard(&m), "Kumo: Before\n\nHow it travels\n\nAfter");
    m.press("Show code");
    assert_eq!(heard(&m), code);
    m.press("Show picture");
    assert_eq!(heard(&m), "Kumo: Before\n\nHow it travels\n\nAfter");
}

#[test]
fn a_picture_waits_for_the_focus_to_leave_the_code_it_replaces() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    let copy = m.named(AccessibilityRole::Button, "Copy code").unwrap();
    m.core.set_states(copy, FOCUSED);
    m.settle();
    m.answer(asked, picture([40, 20], None));
    assert!(m.images.is_empty() && m.props.contains_key(&copy));
    assert_eq!(m.button("Show code"), None);

    m.core.set_states(copy, 0);
    m.settle();
    assert_eq!(m.images.len(), 1);
    assert!(!m.says("<rect/>"));
}

#[test]
fn show_code_turns_one_of_two_identical_diagrams() {
    let twice = format!("{}\n\n{}", fenced(SVG), fenced(SVG));
    let mut m = Mounted::new(&[&twice, &fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, picture([40, 20], None));
    m.asks_nothing();
    assert_eq!(m.images.len(), 3, "one drawing serves them all");
    m.press("Show code");
    assert_eq!(m.images.len(), 2);
    m.press("Show picture");
    assert_eq!(m.images.len(), 3);
}

#[test]
fn a_resized_card_keeps_its_old_picture_until_the_new_one_lands() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    let old = asked.form;
    m.answer(asked, picture([40, 20], None));
    m.core.set_viewport(Size::new(Points(400.0), Points(300.0)));
    m.settle();
    let asked = m.next();
    assert_ne!(asked.form, old);
    assert_eq!(m.images.values().collect::<Vec<_>>(), [&[40, 20]]);
    m.answer(asked, picture([30, 15], None));
    assert_eq!(m.images.values().collect::<Vec<_>>(), [&[30, 15]]);
}

/// Mutations: draw it in the message's box; leave the chat's own picture out; scroll one way only.
#[test]
fn expand_shows_one_picture_over_the_chat_in_twice_its_box_and_scrolls_both_ways() {
    let twice = format!("{}\n\n{}", fenced(SVG), fenced(SVG));
    let mut m = Mounted::new(&[&twice]);
    let asked = m.next();
    let usual = asked.form.fit;
    assert!(usual.admits([400, 560]) && !usual.admits([480, 1]) && !usual.admits([1, 561]));
    m.answer(asked, picture([440, 500], None));
    assert_eq!(m.images.len(), 2);

    m.press("Expand");
    let asked = m.next();
    let large = asked.form.fit;
    assert!(large.admits([800, 1_120]) && !large.admits([960, 1]) && !large.admits([1, 1_121]));
    assert!(m.images.values().eq(&[[440, 500]; 3]), "it waits");
    m.answer(asked, picture([880, 1_000], None));
    let mut sizes: Vec<_> = m.images.values().copied().collect();
    sizes.sort_unstable();
    assert_eq!(
        sizes,
        [[440, 500], [440, 500], [880, 1_000]],
        "the chat's stay"
    );

    let (&image, _) = m.images.iter().find(|(_, size)| size[0] == 880).unwrap();
    let size = |id| m.core.measure(id).expect("it is laid out").frame.size;
    assert_eq!(size(image), Size::new(Points(880.0), Points(1_000.0)));
    let across = m.larger();
    let around = std::iter::successors(Some(across), |id| m.parents.get(id).copied());
    let down = around
        .skip(1)
        .find(|id| m.props.get(id).is_some_and(|p| p.focus_stop(false)))
        .expect("Tab stops at what scrolls down");
    assert!(m.moves_by_keys(), "and at what scrolls across");
    assert!(size(across).width.0 <= 480.0 - 32.0, "{:?}", size(across));
    let close = m
        .core
        .measure(m.button("Close").expect("it closes"))
        .unwrap();
    let under = close.page.y.0 + close.frame.size.height.0;
    let at = m.core.measure(down).expect("it is laid out");
    let end = at.page.y.0 + at.frame.size.height.0;
    assert!(at.page.y.0 >= under && end <= 300.0 - 16.0, "{at:?}");

    m.press("Close");
    assert!(m.images.values().eq(&[[440, 500]; 2]));
    m.press("Expand");
    assert!(m.images.values().any(|size| *size == [880, 1_000]));
    m.asks_nothing();
}

/// The view over the chat.
fn over(m: &Mounted) -> Option<NodeId> {
    m.named(AccessibilityRole::Dialog, "Diagram")
}

#[test]
fn of_two_diagrams_expanded_at_once_only_the_first_opens() {
    let twice = format!("{}\n\n{}", fenced(SVG), fenced(SVG));
    let mut m = Mounted::new(&[&twice]);
    let asked = m.next();
    m.answer(asked, picture([40, 20], None));
    let buttons = m.buttons("Expand");
    assert_eq!(buttons.len(), 2);
    for &button in &buttons {
        let press = EventPayload::Press(PressEvent::default());
        assert!(m.core.component_event(button, EventKind::Press, &press));
    }
    m.settle();
    assert!(over(&m).is_some());
    m.focused.clear();
    m.press("Close");
    assert_eq!(m.focused, [buttons[0]]);
}

#[test]
fn keys_and_the_wheel_move_no_chat_under_an_expanded_diagram() {
    let (mut m, offsets) = drawn_low("Expand");
    let line = m.top("Line 10 ");
    m.press("Expand");
    drop(m.sent.take());
    for key in ["End", "Home", "PageUp", "PageDown", "ArrowUp", "ArrowDown"] {
        m.key(key);
        m.look();
        assert_eq!((&m.offsets, m.top("Line 10 ")), (&offsets, line), "{key}");
    }
    m.notch(-1.0);
    m.look();
    assert!(m.sent.take().is_empty());
    m.press("Close");
    m.key("End");
    assert_ne!(m.offsets, offsets);
}

/// Mutations: keep it as its host hides; close it on no press beside it; leave the pump told; leave
/// the chat within reach; let the focus go with it.
#[test]
fn an_expanded_picture_closes_every_way_and_leaves_the_chat_where_it_was() {
    type Close = fn(&mut Mounted);
    let closes: [(&str, Close); 5] = [
        ("Close", |m| m.press("Close")),
        ("Esc", Mounted::escape),
        ("a press beside it", |m| {
            let over = over(m).expect("it is open");
            let mut behind = m.props.iter().filter_map(|(id, props)| {
                (m.parents.get(id) == Some(&over) && props.accessibility.hidden).then_some(*id)
            });
            let behind = behind.next().expect("what is around it");
            let all = Size::new(Points(480.0), Points(300.0));
            assert_eq!(m.core.measure(behind).unwrap().frame.size, all);
            let press = EventPayload::Press(PressEvent::default());
            assert!(m.core.component_event(behind, EventKind::Press, &press));
            m.settle();
        }),
        ("the pump's Esc", |m| {
            m.shell.chat.close_expanded();
            m.tell(|conversation, _| conversation.changed());
        }),
        ("the host hides", |m| {
            m.tell(|_, active| active.set(false));
            m.tell(|_, active| active.set(true));
        }),
    ];
    for (way, close) in closes {
        let (mut m, _) = drawn_low("Expand");
        let before = m.offsets.clone();
        m.focused.clear();
        m.press("Expand");
        assert_eq!(m.focused, [m.button("Close").expect("its button")], "{way}");
        let asked = m.next();
        m.answer(asked, picture([880, 200], None));
        assert!(
            over(&m).is_some() && m.shell.chat.expanded().is_some(),
            "{way}"
        );
        assert!(m.ask(Conversation::covered), "{way}");
        m.focused.clear();
        close(&mut m);
        assert!(over(&m).is_none(), "{way}");
        assert!(!m.ask(Conversation::covered), "{way}");
        let expand = (way != "the host hides").then(|| m.button("Expand").expect("its button"));
        assert_eq!(m.focused, Vec::from_iter(expand), "{way}");
        assert_eq!(m.shell.chat.expanded(), None, "{way}");
        if way != "the host hides" {
            assert_eq!(m.offsets, before, "{way}");
        }
        assert!(m.button("Expand").is_some(), "{way}");
    }
}

#[test]
fn a_click_on_the_picture_expands_it() {
    let (mut m, _) = drawn_low("Expand");
    let image = m.named(AccessibilityRole::Image, "Diagram");
    let image = image.expect("the picture");
    assert!(!m.props[&image].focus_stop(true), "Expand is Tab's");
    m.click(image);
    assert!(over(&m).is_some());
    m.focused.clear();
    m.press("Close");
    let message_box = m.named(AccessibilityRole::Group, "Message box");
    assert_eq!(m.focused, [message_box.unwrap()], "it had the focus before");
}

/// The system scrolls the chat to what takes the focus, and the chat can move on under the picture.
/// Mutation: put the focus on a button out of sight.
#[test]
fn an_expanded_picture_leaves_the_chat_still_where_its_button_is_out_of_sight() {
    for cut in [false, true] {
        let (mut m, _) = drawn_low("Expand");
        m.press("Expand");
        let asked = m.next();
        m.answer(asked, picture([880, 200], None));
        let list = m.core.measure(m.list()).expect("it is laid out");
        let button = m
            .core
            .measure(m.button("Expand").expect("its button"))
            .unwrap();
        let below = button.page.y.0 + button.frame.size.height.0 - list.page.y.0;
        // With its last point above the list's top edge, or half of it.
        let past = if cut {
            button.frame.size.height.0 / 2.0
        } else {
            0.0
        };
        let to = m.offsets[&m.list()] + below - past;
        m.scroll_to(to);
        let before = m.offsets.clone();
        m.focused.clear();
        m.press("Close");
        let message_box = m.named(AccessibilityRole::Group, "Message box");
        assert_eq!(m.focused, [message_box.unwrap()], "cut {cut}");
        assert_eq!(m.offsets, before, "cut {cut}");
    }
}

/// Draws all that is asked for at each of `stops` before it scrolls on, and returns the sources
/// each stop drew. Diagrams on screen together can ask in any order, so a stop's are sorted.
fn drawn_along(m: &mut Mounted, stops: impl Iterator<Item = u16>) -> Vec<Vec<String>> {
    let stops = stops.map(|y| {
        let mut sources = Vec::new();
        m.scroll_to(f32::from(y));
        m.look();
        while m.draws() {
            let asked = m.next();
            sources.push(asked.source.clone());
            m.answer(asked, picture([440, 30], None));
            m.look();
        }
        sources.sort_unstable();
        sources
    });
    stops.collect()
}

/// Twelve answers of one diagram each, more than are kept, with `words` either side of each, and
/// the diagrams' sources.
fn twelve(words: &str) -> (Mounted, Vec<String>) {
    let sources: Vec<_> = (50..62)
        .map(|n| SVG.replace("40", &n.to_string()))
        .collect();
    let answers = sources.iter().map(|source| {
        let diagram = fenced(source);
        format!("{words}\n\n{diagram}\n\n{words}")
    });
    let answers: Vec<_> = answers.collect();
    let answers: Vec<_> = answers.iter().map(String::as_str).collect();
    (Mounted::new(&answers), sources)
}

#[test]
fn a_diagram_on_screen_is_drawn_however_many_the_list_keeps_mounted() {
    let (mut m, sources) = twelve("");
    let drawn = drawn_along(&mut m, (0..2_000).step_by(50));
    assert_eq!(drawn.concat(), sources);
}

#[test]
fn an_expanded_picture_is_drawn_however_many_the_list_keeps_mounted() {
    let words = "Some words in a paragraph that goes on for a while. ".repeat(8);
    let (mut m, _) = twelve(&words);
    let down = (0..7_000).step_by(100);
    drawn_along(&mut m, down.clone().rev());
    drawn_along(&mut m, down.clone());
    drawn_along(&mut m, down.rev());
    m.press("Expand");
    let asked = m.next();
    assert!(asked.form.fit.admits([800, 1]), "twice the box");
    m.answer(asked, picture([880, 60], None));
    assert!(m.images.values().any(|size| *size == [880, 60]));
}

/// `lines` of text, a paragraph each, from "Line `from`" on.
pub(in super::super) fn lines(from: usize, lines: usize) -> String {
    let lines = (from..from + lines).map(|n| format!("Line {n} of it."));
    lines.collect::<Vec<_>>().join("\n\n")
}

/// A picture so large in bytes that another only fits once it is gone.
const WIDE: [u32; 2] = [65_000, 100];

/// Scrolls on from `at` until the text holding `words` is `down` points under the list's top, and
/// returns where that is.
pub(in super::super) fn bring(m: &mut Mounted, at: f32, words: &str, down: f32) -> f32 {
    let list = m.core.measure(m.list()).unwrap().page.y.0;
    let at = at + m.top(words) - list - down;
    m.scroll_to(at);
    at
}

#[test]
fn a_short_picture_stays_in_sight_when_its_code_filled_the_viewport() {
    let source = format!("flowchart LR\n{}", "A --> B\n".repeat(40));
    let answer = [charted(source.trim()), lines(0, 30)].join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 0 of it.", 320.0);
    let request = m.next();
    m.answer(request, picture([410, 69], None));
    let image = m.core.measure(*m.images.keys().next().unwrap()).unwrap();
    let list = m.core.measure(m.list()).unwrap();
    let top = image.page.y - list.page.y;
    assert!(
        top >= Points::ZERO && top + image.frame.size.height <= list.frame.size.height,
        "{top:?}"
    );
}

#[test]
fn scrolling_up_to_a_shorter_picture_keeps_the_passage_below_it() {
    let source = format!("flowchart LR\n{}", "A --> B\n".repeat(10));
    let answer = [
        "Making tea:",
        &charted(source.trim()),
        "And a small lab:",
        &lines(0, 30),
    ]
    .join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    let at = bring(&mut m, 0.0, "And a small lab:", -15.0);
    let before = m.top("And a small lab:");
    m.notch(-1.0);
    m.scroll_to(at - 96.0);
    let request = m.next();
    assert_eq!(m.top("And a small lab:"), before + 96.0);
    m.deliver(request, picture([410, 69], None));
    let settled = (0..60).any(|_| {
        let idle = m.turn();
        assert_eq!(m.top("And a small lab:"), before + 96.0);
        idle
    });
    assert!(settled);
    assert_eq!(m.images.len(), 1);
}

#[test]
fn a_new_answer_and_a_late_picture_keep_the_place_reached_by_paging() {
    let source = format!("flowchart LR\n{}", "A --> B\n".repeat(10));
    let answer = [lines(0, 20), charted(source.trim()), lines(20, 30)].join("\n\n");
    let publish = |m: &mut Mounted| {
        a_row_comes(m);
        m.tell(|conversation, _| conversation.changed());
    };
    for height in [69, 410] {
        for order in ["row first", "picture first", "together"] {
            let mut m = Mounted::new(&[&answer]);
            m.scroll_to(0.0);
            bring(&mut m, 0.0, "Line 20 ", 280.0);
            let drawing = m.next();
            m.key("PageDown");
            let before = m.top("Line 20 ");
            if order == "row first" {
                publish(&mut m);
            }
            m.deliver(drawing, picture([410, height], None));
            if order != "together" {
                m.settle();
            }
            if order != "row first" {
                publish(&mut m);
            }
            assert_eq!(m.images.len(), 1);
            assert_eq!(m.top("Line 20 "), before, "{order}");
            let Reading::At(anchor) = m.ask(|c| c.reading.get_untracked()) else {
                panic!("the list remembers the passage");
            };
            assert_eq!(
                anchor.offset,
                m.core.list_scroll_position(m.list()).unwrap().offset.0
            );
        }
    }
}

#[test]
fn a_late_taller_picture_keeps_where_the_reader_went_while_it_was_drawing() {
    for line in ["Line 5 ", "Line 19 ", "Line 25 "] {
        let answer = [lines(0, 20), fenced(SVG), lines(20, 30)].join("\n\n");
        let mut m = Mounted::new(&[&answer]);
        m.scroll_to(0.0);
        let at = bring(&mut m, 0.0, "Line 20 ", 110.0);
        let request = m.next();
        bring(&mut m, at, line, 15.0);
        let before = m.top(line);
        m.answer(request, picture([410, 410], None));
        assert_eq!(m.images.len(), 1);
        assert_eq!(m.top(line), before, "{line}");
    }
}

#[test]
fn two_cards_replaced_together_keep_the_words_between_or_after_them() {
    let first = fenced(SVG);
    let rest = [lines(0, 20), fenced(SVG), lines(20, 30)].join("\n\n");
    for (line, split) in [("Line 10 ", false), ("Line 25 ", false), ("Line 25 ", true)] {
        let mut m = if split {
            Mounted::new(&[&first, &rest])
        } else {
            Mounted::new(&[&format!("{first}\n\n{rest}")])
        };
        m.scroll_to(0.0);
        let request = m.next();
        bring(&mut m, 0.0, line, 15.0);
        let before = m.top(line);
        m.answer(request, picture([410, 170], None));
        assert_eq!(m.images.len(), 2);
        assert_eq!(m.top(line), before, "{line}");
    }
}

#[test]
fn a_picture_that_gives_up_its_room_moves_nothing_being_read() {
    let second = SVG.replace("40", "50");
    let answer = format!("{}\n\n{}\n\n{}", fenced(SVG), lines(0, 30), fenced(&second));
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, picture(WIDE, None));
    let button = m.button("Show code").expect("the picture has its button");
    m.core.set_states(button, FOCUSED);

    let at = bring(&mut m, 0.0, "Line 5 ", 0.0);
    m.asks_nothing();
    bring(&mut m, at, "Line 28 ", 150.0);
    let before = m.top("Line 28 ");
    let asked = m.next();
    assert!(asked.source.contains("50"), "the second is on screen");
    let empty = [1, 1];
    assert!(m.images.values().eq(&[empty]), "the first's plate is empty");
    assert_eq!(m.top("Line 28 "), before);
    assert!(m.props.contains_key(&button), "the focus has its button");
    m.answer(asked, picture([440, 30], None));
    assert_eq!(m.top("Line 28 "), before);

    m.scroll_to(0.0);
    let asked = m.next();
    assert!(!asked.source.contains("50"), "it is drawn again once seen");
    m.answer(asked, picture(WIDE, None));
    assert!(m.images.values().any(|size| *size == WIDE));
}

/// Two cards of one diagram share its picture, but not what becomes of their plates.
#[test]
fn an_empty_plate_that_cannot_be_drawn_is_code_in_its_own_card() {
    let twice = [fenced(SVG), lines(0, 30), fenced(SVG), lines(30, 30)].join("\n\n");
    let mut m = Mounted::new(&[&twice, &fenced(&SVG.replace("40", "50"))]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, picture(WIDE, None));
    let at = bring(&mut m, 0.0, "Line 59 ", 150.0);
    let asked = m.next();
    assert!(asked.source.contains("50"));
    assert!(
        m.images.values().eq(&[[1, 1], [1, 1]]),
        "both gave up theirs"
    );
    m.answer(asked, picture([440, 30], None));

    bring(&mut m, at, "Line 30 ", 150.0);
    let asked = m.next();
    let button = m.buttons("Show code")[1];
    m.core.set_states(button, FOCUSED);
    let before = m.top("Line 29 ");
    m.answer(asked, Drawn::Refused);
    m.asks_nothing();
    assert!(m.props.contains_key(&button), "the focus has its button");
    assert!(
        m.says("Show picture") && m.says("0 0 40 20"),
        "this one is code"
    );
    assert_eq!(m.top("Line 29 "), before);
    let empty = m.images.values().filter(|size| **size == [1, 1]);
    assert_eq!(empty.count(), 1, "the other keeps its plate");
}

/// How far `button` reaches past the list's lower edge.
pub(in super::super) fn past(m: &Mounted, button: NodeId) -> f32 {
    let end = |id| {
        let at = m.core.measure(id).expect("it is laid out");
        at.page.y.0 + at.frame.size.height.0
    };
    end(button) - end(m.list())
}

/// How far `label`'s button does.
fn below(m: &Mounted, label: &str) -> f32 {
    past(m, m.button(label).expect("the button shows"))
}

/// Brings `label`'s button to 10 points above the list's lower edge.
pub(in super::super) fn low(m: &mut Mounted, label: &str) {
    let list = m.list();
    let at = m.offsets.get(&list).copied().unwrap_or_default() + below(m, label) + 10.0;
    m.scroll_to(at);
    assert!((below(m, label) + 10.0).abs() < 0.5, "{label} is in view");
}

/// A drawn diagram with long code, `label`'s button near the list's lower edge, and where that is.
fn drawn_low(label: &str) -> (Mounted, HashMap<NodeId, f32>) {
    let long = SVG.replace("<rect/>", &"\n<rect/>".repeat(20));
    let answer = [lines(0, 10), fenced(&long), lines(10, 30)].join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    m.answer(asked, picture([440, 100], None));
    low(&mut m, label);
    let at = m.offsets.clone();
    (m, at)
}

#[test]
fn a_pressed_button_stays_in_view_when_its_card_changes_height() {
    let (mut m, _) = drawn_low("Show code");
    m.press("Show code");
    assert!((below(&m, "Show picture") + RING_REACH).abs() < 0.5);

    m.press("Show picture");

    let answer = [lines(0, 10), fenced(SVG), lines(10, 30)].join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    m.answer(asked, picture([440, 100], None));
    low(&mut m, "Show code");
    let still = m.offsets.clone();
    m.press("Show code");
    assert!(below(&m, "Show picture") <= -RING_REACH);
    assert_eq!(m.offsets, still, "nothing moves for a button in view");
}

/// Mutations: leave the strip out from under Latest; keep a pressed button in view behind it.
#[test]
fn a_diagrams_button_behind_latest_takes_no_press_until_it_is_scrolled_clear() {
    SHORT.set(true);
    let (mut m, _) = drawn_low("Show code");
    let strip = m.ask(|_| under_newest().0);
    let latest = m.button("Latest ↓").expect("Latest shows");
    let slot = m.parents[&latest];
    let mut others = m
        .parents
        .iter()
        .filter(|&(id, at)| *at == slot && *id != latest);
    let (&cover, _) = others.next().expect("the strip under Latest");
    assert!(!m.props[&cover].focus_stop(true), "Tab passes it by");
    m.click(m.button("Show code").expect("it is mounted"));
    assert!(m.button("Show code").is_some(), "behind the strip");

    let at = m.offsets[&m.list()];
    m.scroll_to(at + strip);
    m.click(m.button("Show code").expect("it is in view"));
    assert!(m.button("Show code").is_none(), "clear of the strip");
    assert!((below(&m, "Show picture") + strip + RING_REACH).abs() < 0.5);
}

#[test]
fn a_second_press_drops_the_scroll_for_the_first() {
    for turns in 1..=2 {
        let (mut m, before) = drawn_low("Show code");
        m.tap("Show code");
        for _ in 0..turns {
            m.turn();
        }
        assert_eq!(m.offsets, before, "not scrolled yet");
        m.press("Show picture");
        assert!((below(&m, "Show code") + 10.0).abs() < 0.5);
        assert_eq!(m.offsets, before, "after {turns}");
    }
}

#[test]
fn a_press_on_another_diagram_shows_that_ones_button() {
    let long = SVG.replace("<rect/>", &"\n<rect/>".repeat(20));
    let answer = [
        lines(0, 10),
        fenced(&long),
        fenced(&long.replace("40", "50")),
        lines(10, 30),
    ];
    let mut m = Mounted::new(&[&answer.join("\n\n")]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    for _ in 0..2 {
        let asked = m.next();
        m.answer(asked, picture([440, 100], None));
    }
    m.tap("Show code");
    m.turn();
    m.press("Show code");
    let shown = m.buttons("Show picture");
    assert_eq!(shown.len(), 2);
    assert!((past(&m, shown[1]) + RING_REACH).abs() < 0.5);
}

#[test]
fn a_reader_who_moves_as_the_code_is_measured_is_left_there() {
    for key in ["Home", "PageUp"] {
        let (mut unpressed, _) = drawn_low("Show code");
        unpressed.key(key);
        let there = unpressed.offsets[&unpressed.list()];
        for turns in 0..=2 {
            let (mut m, before) = drawn_low("Show code");
            m.tap("Show code");
            for _ in 0..turns {
                m.turn();
            }
            assert_eq!(m.offsets, before, "not scrolled yet");
            m.key(key);
            assert_eq!(m.offsets[&m.list()], there, "{key} after {turns}");
        }
    }
}

/// The code of a diagram far down its answer and lists taller than its picture, with its button
/// near the lower edge.
fn tall_code() -> Mounted {
    let long = SVG.replace("<rect/>", &"\n<rect/>".repeat(60));
    let answer = [lines(0, 60), fenced(&long)].join("\n\n");
    let mut m = Mounted::new(&[&answer, &lines(60, 60)]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 59 ", 0.0);
    let asked = m.next();
    m.answer(asked, picture([440, 100], None));
    m.press("Show code");
    assert!((below(&m, "Show picture") + RING_REACH).abs() < 0.5);
    m
}

/// The list takes a card this far above it off screen, before the card has its new height.
#[test]
fn a_picture_shorter_than_its_code_by_lists_is_still_shown_with_its_button() {
    let mut m = tall_code();
    m.press("Show picture");
    let shows = |m: &Mounted| {
        let list = m.core.measure(m.list()).expect("it is laid out").page.y.0;
        let button = m.button("Show code").expect("the button shows");
        let top = m.core.measure(button).expect("it is laid out").page.y.0;
        top >= list + LIST_TOP && below(m, "Show code") <= -RING_REACH
    };
    assert!(shows(&m));
    m.core.set_viewport(Size::new(Points(480.0), Points(320.0)));
    m.settle();
    assert!(shows(&m), "the reader's place is there too");
}

#[test]
fn a_picture_taken_off_screen_stays_there_once_the_reader_or_the_rows_move() {
    let moves: [fn(&mut Mounted); 2] = [|m| m.notch(1.0), a_row_comes];
    for moves in moves {
        let mut m = tall_code();
        let before = m.offsets.clone();
        m.tap("Show picture");
        m.turn();
        moves(&mut m);
        m.settle();
        assert_eq!(m.offsets, before);
    }
}

/// A full window of history with more on both sides, and a diagram alone in event `at`.
fn between_pages(at: u64) -> Mounted {
    let long = SVG.replace("<rect/>", &"\n<rect/>".repeat(20));
    Mounted::loaded(Some, None, |threads| {
        for from in [201, 151, 101, 51, 1] {
            let events = page_of(from, at, &fenced(&long));
            assert_eq!(serve(threads, &events, Some(EventId(from))), 1);
            if from > 1 {
                threads.history_scrolled(HistoryEdge::Older);
            }
        }
    })
}

/// Turns pages with `key` until the diagram at that end of the rows is drawn.
fn drawn_at(m: &mut Mounted, key: &'static str) {
    for _ in 0..100 {
        if m.says("<rect") {
            break;
        }
        m.key(key);
    }
    m.key(key);
    let asked = m.next();
    m.answer(asked, picture([440, 100], None));
}

/// The shell hears the list, and how many pages it then reads, each answered with `events`.
fn pages_read(m: &mut Mounted, events: &[PageEvent]) -> usize {
    m.hear_list();
    let mut read = 0;
    for _ in 0..3 {
        let chat = &m.shell.chat;
        chat.fixture_update(|threads, _| read += serve(threads, events, None));
        m.tell(|conversation, _| conversation.changed());
        m.hear_list();
    }
    read
}

/// The scroll stops short of the clamp, so by itself it brings no edge in view and reads no page.
/// If the panel then grows and shows that edge, one page is read and the button stays put.
#[test]
fn showing_a_button_beside_the_newer_edge_reads_one_page_at_most() {
    let newer = page_of(201, 0, "");
    let mut m = between_pages(200);
    drawn_at(&mut m, "PageDown");
    let at = m.offsets[&m.list()] + below(&m, "Show code");
    m.scroll_to(at);
    m.sent.take();
    m.press("Show code");
    assert!((below(&m, "Show picture") + RING_REACH).abs() < 0.5);
    assert_eq!(pages_read(&mut m, &newer), 0);
    assert!((below(&m, "Show picture") + RING_REACH).abs() < 0.5);

    let top = |m: &Mounted| m.top("Show picture");
    let before = top(&m);
    m.core.set_viewport(Size::new(Points(480.0), Points(400.0)));
    m.settle();
    assert_eq!(pages_read(&mut m, &newer), 1);
    assert!(m.says("Line 201 of it."));
    assert!((top(&m) - before).abs() < 0.5, "{} {before}", top(&m));
}

/// The notch moves nothing at the clamp, so the list is looked at on the next frame.
#[test]
fn a_press_leaves_a_wheel_notch_its_page() {
    let mut m = between_pages(200);
    drawn_at(&mut m, "PageDown");
    m.sent.take();
    m.notch(1.0);
    m.tap("Expand");
    m.settle();
    assert_eq!(pages_read(&mut m, &page_of(201, 0, "")), 1);
}

/// The other way round, the notch comes while the press still has its scroll to make.
#[test]
fn a_wheel_notch_at_the_clamp_drops_the_scroll_of_a_press() {
    for turns in 0..=2 {
        let mut m = between_pages(1);
        drawn_at(&mut m, "PageUp");
        m.key("Home");
        m.sent.take();
        m.tap("Show code");
        for _ in 0..turns {
            m.turn();
        }
        m.notch(-1.0);
        m.settle();
        assert_eq!(m.offsets[&m.list()], 0.0, "after {turns}");
        assert_eq!(pages_read(&mut m, &[]), 1, "after {turns}");
    }
}

#[test]
fn showing_a_button_beside_the_older_edge_reads_no_page() {
    let mut m = between_pages(1);
    drawn_at(&mut m, "PageUp");
    m.press("Show code");
    m.sent.take();
    m.press("Show picture");
    let list = m.core.measure(m.list()).expect("it is laid out").page.y.0;
    let button = m.button("Show code").expect("the button shows");
    let top = m.core.measure(button).expect("it is laid out").page.y.0;
    let clear = LIST_TOP + RING_REACH;
    assert!((clear..clear + 8.0).contains(&(top - list)), "{top}");
    assert_eq!(pages_read(&mut m, &[]), 0);
}

/// The 50 events from `from`, newest first, where `at` holds `diagram`.
fn page_of(from: u64, at: u64, diagram: &str) -> Vec<PageEvent> {
    let event = |id| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run: None,
        kind: PageEventKind::AssistantText,
        text: if id == at {
            diagram.to_owned()
        } else {
            format!("Line {id} of it.")
        },
        cut: false,
        written: false,
    };
    (from..from + 50).rev().map(event).collect()
}

/// An answer starts in the model, and the list isn't told yet.
pub(in super::super) fn a_row_comes(m: &mut Mounted) {
    m.shell.chat.fixture_update(|_, runs| {
        let run = RunId(7);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        let delta = "Later".into();
        runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
    });
}

/// The model's rows change before the list has them, so what was measured is no longer the place.
#[test]
fn rows_that_changed_since_the_press_drop_its_scroll() {
    let (mut m, before) = drawn_low("Show code");
    m.tap("Show code");
    m.turn();
    a_row_comes(&mut m);
    m.settle();
    assert_eq!(m.offsets, before);
}

/// The code of the diagram below grows it with no press and no change of rows, as an answer being
/// written does.
#[test]
fn a_list_that_follows_its_end_goes_on_following_it() {
    let long = SVG.replace("<rect/>", &"\n<rect/>".repeat(40));
    let mut m = Mounted::new(&[&[fenced(SVG), fenced(&long)].join("\n\n")]);
    for _ in 0..2 {
        let asked = m.next();
        m.answer(asked, picture([440, 40], None));
    }
    let list = m.list();
    m.tap("Show code");
    let before = m.offsets[&list];
    m.tell(|c, _| c.pictures.turn((RowKey::Event(EventId(1)), 1)));
    let top = |id| m.core.measure(id).unwrap().page.y.0;
    let pressed = m.buttons("Show picture")[0];
    assert!(top(pressed) < top(list), "the pressed button is above");
    assert!(m.offsets[&list] >= before, "it doesn't go back up");
    assert_eq!(m.ask(|c| c.reading.get_untracked()), Reading::Following);
}

/// The picture that takes the room is then too near to give it back.
#[test]
fn an_empty_plate_with_no_room_is_code() {
    let second = SVG.replace("40", "50");
    let answer = [fenced(SVG), lines(0, 10), fenced(&second), lines(10, 14)].join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, picture(WIDE, None));
    let at = bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    assert!(asked.source.contains("50"));
    assert!(
        m.images.values().eq(&[[1, 1]]),
        "the first gave up its room"
    );
    m.answer(asked, picture(WIDE, None));

    bring(&mut m, at, "Line 0 ", 60.0);
    m.asks_nothing();
    assert!(m.images.values().eq(&[WIDE]), "the second keeps its room");
    assert!(
        m.says("Show picture") && m.says("0 0 40 20"),
        "the first is code"
    );
}

/// The picture with the room and the diagram without it are both on screen.
#[test]
fn a_diagram_with_no_room_stays_code_and_nothing_looks_again_at_rest() {
    let mut m = Mounted::new(&[&[fenced(SVG), fenced(&SVG.replace("40", "50"))].join("\n\n")]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, picture(WIDE, None));
    m.asks_nothing();
    assert!(m.images.values().eq(&[WIDE]), "only one has the room");
    let changes = |m: &mut Mounted| m.ask(|c| c.pictures.changed().get_untracked());
    let before = changes(&mut m);
    m.asks_nothing();
    m.asks_nothing();
    assert_eq!(changes(&mut m), before, "nothing changed at rest");
}

/// The far picture goes, and the wide one on screen still leaves no room.
#[test]
fn a_picture_given_up_in_vain_leaves_its_card_too() {
    let [second, third] = ["50", "60"].map(|width| fenced(&SVG.replace("40", width)));
    let answers = [
        [fenced(SVG), lines(0, 10)].join("\n\n"),
        [second, third, lines(10, 14)].join("\n\n"),
    ];
    let mut m = Mounted::new(&[&answers[0], &answers[1]]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, picture([60, 30], None));
    let at = bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    m.answer(asked, picture(WIDE, None));
    bring(&mut m, at, "Line 10 ", 100.0);
    m.asks_nothing();
    let mut shown: Vec<_> = m.images.values().copied().collect();
    shown.sort_unstable();
    assert_eq!(shown, [[1, 1], WIDE]);
}

#[test]
fn only_a_card_a_viewport_away_gives_up_its_picture() {
    let full = |ids: std::ops::Range<usize>| -> (Vec<Kept>, Vec<Card>) {
        let cards = (0..).zip(ids.clone());
        let cards = cards.map(|(id, n)| Card {
            id,
            ..on_card(n, boxed(1))
        });
        (
            ids.map(|n| kept(n, boxed(1), [1, 1])).collect(),
            cards.collect(),
        )
    };
    let empty = |store: &[Kept]| -> Vec<String> {
        let empty = store.iter().filter(|kept| kept.shown.image.is_none());
        empty.map(|kept| kept.source.text.to_string()).collect()
    };
    let (mut store, mut cards) = full(0..MOST);
    let mut away: HashMap<_, _> = (0..).zip([-1.0; MOST]).collect();
    away.insert(3, 0.99);
    assert!(!room(&mut store, &cards, &away), "none is far enough");
    away.extend([(4, 1.0), (5, 2.0)]);
    assert!(room(&mut store, &cards, &away));
    assert_eq!(empty(&store), ["5"], "the farthest");
    assert_eq!(store.len(), MOST, "its plate stays");

    let (mut store, _) = full(0..MOST);
    cards.push(Card {
        id: 90,
        ..on_card(5, boxed(1))
    });
    away.insert(90, 0.5);
    assert!(room(&mut store, &cards, &away));
    assert_eq!(empty(&store), ["4"], "a copy of 5 is near");
}

#[test]
fn a_picture_scrolled_away_with_the_focus_in_its_card_is_kept() {
    let (mut m, _) = twelve("");
    let asked = m.next();
    m.answer(asked, picture([440, 30], None));
    let button = m.button("Show code").unwrap();
    m.core.set_states(button, FOCUSED);
    m.settle();
    drawn_along(&mut m, (0..2_000).step_by(50));
    assert!(m.props.contains_key(&button), "the focus has its button");
}

#[test]
fn a_picture_drawn_over_the_chat_stands_in_for_the_usual_one_only_at_the_usual_size() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, picture([160, 560], None));
    m.press("Expand");
    let asked = m.next();
    m.answer(asked, picture([300, 1_050], None));
    assert!(!m.moves_by_keys(), "nothing to move across");
    m.press("Close");

    m.core.set_viewport(Size::new(Points(470.0), Points(300.0)));
    m.settle();
    let height = |m: &Mounted| {
        assert!(m.images.values().eq(&[[300, 1_050]]));
        let image = m.images.keys().next().unwrap();
        m.core.measure(*image).unwrap().frame.size.height
    };
    assert_eq!(height(&m), Points(560.0), "until it is drawn again");
    let asked = m.next();
    assert!(!asked.form.fit.admits([1, 561]));
    m.answer(asked, Drawn::Refused);
    assert_eq!(height(&m), Points(560.0), "and when it can't be");
}

/// A Mac takes the focus off a view told it can't have it, even when it can again at once.
#[test]
fn an_expanded_picture_drawn_again_never_stops_taking_the_focus() {
    let mut m = Mounted::new(&[&charted(CHART)]);
    m.core.set_appearance(Appearance::Light);
    m.settle();
    let asked = m.next();
    m.answer(asked, inked([440, 100], None, Ink::Day));
    m.press("Expand");
    let asked = m.next();
    m.answer(asked, inked([880, 200], None, Ink::Day));
    let area = m.larger();
    assert!(m.moves_by_keys());

    m.focusable.clear();
    m.core.set_appearance(Appearance::Dark);
    m.settle();
    for _ in 0..2 {
        let asked = m.next();
        assert_eq!(asked.form.ink, Ink::Dusk);
        let size = if asked.form.expanded {
            [860, 200]
        } else {
            [430, 100]
        };
        m.answer(asked, inked(size, None, Ink::Dusk));
    }
    assert!(m.images.values().any(|size| *size == [860, 200]));
    assert_eq!(m.larger(), area, "the same view");
    let told = m.focusable.iter().filter(|(id, _)| *id == area);
    assert!(told.clone().all(|(_, can)| *can), "{told:?}");
    assert!(m.moves_by_keys());
}

#[test]
fn only_a_shown_picture_can_be_expanded() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    assert_eq!(m.button("Expand"), None, "code has nothing to expand");
    m.answer(asked, picture([40, 20], None));
    assert!(m.button("Expand").is_some());
    m.press("Show code");
    assert_eq!(m.button("Expand"), None);
}

/// Mutations: take the failure for the message's picture; ask again while it is open.
#[test]
fn a_picture_that_cannot_be_drawn_for_the_view_shows_there_as_in_its_message() {
    for failed in [|| Drawn::Refused, || Drawn::Unknown] {
        let mut m = Mounted::new(&[&fenced(SVG)]);
        let asked = m.next();
        m.answer(asked, picture([440, 100], None));
        for _ in 0..3 {
            m.press("Expand");
            let asked = m.next();
            m.answer(asked, failed());
            assert!(m.images.values().eq(&[[440, 100]; 2]));
            m.asks_nothing();
            m.press("Close");
        }

        m.core.set_viewport(Size::new(Points(400.0), Points(300.0)));
        m.settle();
        let asked = m.next();
        assert!(!asked.form.fit.admits([400, 1]), "it is still drawn");
        m.answer(asked, picture([340, 80], None));
        assert!(m.images.values().eq(&[[340, 80]]));
    }
}

/// Mutations: let a failure mark whatever is open; count no openings.
#[test]
fn a_drawing_that_fails_for_a_closed_view_leaves_the_next_to_draw_its_own() {
    for failed in [|| Drawn::Refused, || Drawn::Unknown] {
        let mut m = Mounted::new(&[&fenced(SVG)]);
        let asked = m.next();
        m.answer(asked, picture([440, 100], None));
        m.press("Expand");
        let first = m.next();
        let form = first.form;
        m.press("Close");
        m.press("Expand");
        m.answer(first, failed());
        let asked = m.next();
        assert_eq!(asked.form, form);
        m.answer(asked, picture([880, 200], None));
        assert!(m.images.values().any(|size| *size == [880, 200]));
    }
}

#[test]
fn a_picture_expands_as_it_is_once_the_worker_is_given_up_on() {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let asked = m.next();
    m.answer(asked, picture([440, 100], None));
    for _ in 0..3 {
        let asked = m.next();
        m.answer(asked, Drawn::Unknown);
    }
    m.asks_nothing();
    assert_eq!(m.images.len(), 1);
    m.press("Expand");
    m.asks_nothing();
    assert!(m.images.values().eq(&[[440, 100]; 2]));
}

#[test]
fn leaving_the_conversation_closes_an_expanded_picture_for_good() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    let usual = asked.form;
    m.answer(asked, picture([440, 100], None));
    m.press("Expand");
    let out = m.next();
    m.tell(|conversation, _| {
        let here = conversation.chat.with(|chat| chat.stretch());
        assert!(conversation.pictures.follow((here.0, Some(ThreadId(9)))));
        assert!(conversation.pictures.follow(here));
    });
    assert!(over(&m).is_none());
    m.answer(out, picture([880, 200], None));
    assert!(m.images.is_empty());
    assert_eq!(m.next().form, usual);
}

fn boxed(side: u32) -> Form {
    Form {
        fit: Fit::new([side, side], 1.0).unwrap(),
        ink: Ink::Own,
        expanded: false,
    }
}

fn kept(source: usize, form: Form, size: [u32; 2]) -> Kept {
    let Drawn::Picture(shown) = picture(size, None) else {
        unreachable!("a picture");
    };
    let at = source.try_into().unwrap();
    Kept {
        source: numbered(source),
        form,
        shown,
        drawn: at,
        used: at,
    }
}

fn numbered(source: usize) -> Written {
    Written {
        kind: Kind::Svg,
        text: source.to_string().into(),
    }
}

fn on_card(source: usize, form: Form) -> Card {
    Card {
        id: 0,
        source: numbered(source),
        form: Some(form),
    }
}

fn left(store: &[Kept]) -> Vec<&str> {
    let mut names: Vec<_> = store.iter().map(|kept| &*kept.source.text).collect();
    names.sort_unstable();
    names
}

#[test]
fn room_drops_the_picture_unseen_longest_and_never_one_a_card_shows() {
    let mut store: Vec<_> = (0..MOST).map(|n| kept(n, boxed(1), [1, 1])).collect();
    // Card 0 was resized: it shows the old size until the new one is drawn.
    let mut cards = vec![on_card(0, boxed(2))];
    assert!(room(&mut store, &cards, &HashMap::new()));
    assert_eq!(left(&store), ["0", "2", "3", "4", "5", "6", "7"]);
    assert!(
        room(&mut store, &cards, &HashMap::new()),
        "seven leave room for one"
    );
    assert_eq!(store.len(), MOST - 1);

    store.push(kept(0, boxed(2), [1, 1]));
    assert!(room(&mut store, &cards, &HashMap::new()));
    assert!(
        store
            .iter()
            .all(|kept| *kept.source.text != *"0" || kept.form == boxed(2)),
        "the old size goes once the new one shows"
    );

    store.push(kept(9, boxed(1), [1, 1]));
    cards.extend((2..10).map(|n| on_card(n, boxed(1))));
    assert!(
        !room(&mut store, &cards, &HashMap::new()),
        "every picture is on a card"
    );
    assert_eq!(store.len(), MOST);
}

#[test]
fn room_counts_bytes_with_the_largest_picture_still_to_come() {
    assert_eq!((LARGEST, MOST_BYTES), (8_000_000, 33_554_432));
    let spare = (MOST_BYTES - LARGEST) / 4;
    let cards = [on_card(0, boxed(1)), on_card(1, boxed(1))];
    let mut store = vec![kept(0, boxed(1), [spare, 1])];
    assert!(room(&mut store, &cards, &HashMap::new()), "exactly full");
    store.push(kept(1, boxed(1), [1, 1]));
    assert!(!room(&mut store, &cards, &HashMap::new()), "one pixel over");
}

#[test]
fn a_source_the_check_refuses_starts_no_worker() {
    let draw = drawing("no-brain-here".into());
    let fit = Fit::new([10, 10], 1.0).unwrap();
    let cancelled = Cancel::new();
    cancelled.cancel();
    let form = |ink| Form {
        fit,
        ink,
        expanded: false,
    };
    let drawn = draw(CHART, form(Ink::Day), &cancelled);
    assert!(matches!(drawn, Drawn::Unknown), "a cancel refuses nothing");
    for (source, ink) in [
        ("<svg><script/></svg>", Ink::Own),
        ("sequenceDiagram\nA->>B: hello", Ink::Day),
    ] {
        let drawn = draw(source, form(ink), &Cancel::new());
        assert!(matches!(drawn, Drawn::Refused), "{source}");
    }
}

/// What [`attempts`] makes of `answers`, given in turn, the last for good, and how many it took.
fn attempted(answers: &[Result<u8, DrawError>]) -> (Result<u8, DrawError>, usize) {
    attempted_in(TIME, answers)
}

/// The same, waiting `wait` for the slot.
fn attempted_in(
    wait: Duration,
    answers: &[Result<u8, DrawError>],
) -> (Result<u8, DrawError>, usize) {
    let mut asked = 0;
    let drawn = attempts(wait, || {
        asked += 1;
        answers[asked.min(answers.len()) - 1]
    });
    (drawn, asked)
}

#[test]
fn only_a_drawing_that_ran_out_of_time_is_tried_again_and_once() {
    let late = Err(DrawError::TimedOut);
    assert_eq!(attempted(&[late, Ok(1)]), (Ok(1), 2));
    assert_eq!(attempted(&[late]), (late, 2));
    let busy = Err(DrawError::Busy);
    assert_eq!(attempted(&[busy, late, busy, Ok(1)]), (Ok(1), 4));
    for why in [
        DrawError::Refused(Refusal::Incomplete),
        DrawError::Lost,
        DrawError::Unavailable,
        DrawError::Cancelled,
    ] {
        assert_eq!(attempted(&[Err(why), Ok(1)]), (Err(why), 1));
        assert_eq!(attempted(&[late, Err(why), Ok(1)]), (Err(why), 2));
    }
}

/// The slot of a worker that outlives its end stays taken, so the second try never starts. The
/// diagram has had its time, and isn't asked for again as one that only found the slot taken is.
#[test]
fn a_second_try_that_finds_no_slot_is_out_of_time() {
    let (late, busy) = (Err(DrawError::TimedOut), Err(DrawError::Busy));
    let now = Duration::ZERO;
    assert_eq!(attempted_in(now, &[late, busy]), (late, 2));
    assert_eq!(attempted_in(now, &[busy]), (busy, 1));
}
