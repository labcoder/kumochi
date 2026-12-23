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
    Component, Element, ElementRef, IntoElement, JsEvent, NoEvent, ParentElement, Root, Scope,
    Styled, computed, effect, element_ref, view,
};
use nsh_core::geometry::{Points, Size, point};
use nsh_core::platform::Appearance;
use nsh_core::tailwind::state::FOCUSED;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command, Core, EventKind, EventPayload, KeyEvent,
    MountItem, NativeProps, NodeId, PressEvent, VideoProps, ViewProps, WheelDelta, WheelEvent,
    keymap::Modifiers,
};

use super::super::clip::Open;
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
type Fixture = (Chat, Option<Draw>, Option<Open>, Receiver<Told>, Sent);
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
        let rows = content(
            conversation,
            element_ref(),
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
            ),
        )
        .0;
        view().size_full().flex_col().element_ref(&page).child(rows)
    }
}

pub(in super::super) struct Mounted {
    pub(in super::super) shell: Shell,
    /// No display frame is drawn, as while no host shows.
    held: bool,
    pub(in super::super) core: Core<ApproxTextEngine>,
    clock: Clock,
    _time: ClockGuard,
    woken: Arc<AtomicBool>,
    asked: mpsc::Receiver<Asked>,
    tell: async_channel::Sender<Told>,
    sent: Sent,
    props: HashMap<NodeId, Box<ViewProps>>,
    text: HashMap<NodeId, String>,
    parents: HashMap<NodeId, NodeId>,
    images: HashMap<NodeId, [u32; 2]>,
    pub(in super::super) videos: HashMap<NodeId, VideoProps>,
    /// Each place a video was told to jump to.
    pub(in super::super) seeks: Vec<f64>,
    fills: HashMap<NodeId, u32>,
    applied: HashMap<NodeId, u32>,
    offsets: HashMap<NodeId, f32>,
    /// Each time a view was told whether the focus can be on it.
    focusable: Vec<(NodeId, bool)>,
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

    /// The same, with videos opened by `open`, or off.
    pub(in super::super) fn with_media(
        mut events: Vec<PageEvent>,
        switch: fn(Draw) -> Option<Draw>,
        open: Option<Open>,
    ) -> Self {
        events.reverse();
        Self::loaded(switch, open, |threads| {
            serve(threads, &events, None);
        })
    }

    /// The conversation whose history `load` reads.
    fn loaded(
        switch: fn(Draw) -> Option<Draw>,
        open: Option<Open>,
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
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(480.0), Points(300.0)));
        let woken = Arc::new(AtomicBool::default());
        let wake = Arc::clone(&woken);
        core.set_task_notify(Arc::new(move || wake.store(true, Ordering::Relaxed)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<App>(|| ()));
        let mut mounted = Self {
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
            parents: HashMap::new(),
            images: HashMap::new(),
            videos: HashMap::new(),
            seeks: Vec::new(),
            fills: HashMap::new(),
            applied: HashMap::new(),
            offsets: HashMap::new(),
            focusable: Vec::new(),
        };
        mounted.settle();
        mounted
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
                MountItem::ViewProps { id, props } => {
                    self.focusable.extend(props.focusable.map(|can| (id, can)));
                    self.props.insert(id, props);
                }
                MountItem::ViewStyle { id, style, .. } => {
                    self.fills.insert(id, style.background_color.0);
                }
                MountItem::Insert { child, parent, .. } => {
                    self.parents.insert(child, parent);
                }
                MountItem::AccessibilityLabel { id, label } => {
                    if let Some(props) = self.props.get_mut(&id) {
                        props.accessibility.label = label;
                    }
                }
                MountItem::Text { id, text, .. } => {
                    self.text.insert(id, text.text.clone());
                }
                MountItem::Image { id, source, .. } => {
                    let data = source.and_then(|source| source.data);
                    let (width, height, _) = data.as_ref().and_then(|d| d.rgba()).unwrap();
                    self.images.insert(id, [width, height]);
                }
                MountItem::NativeProps {
                    id,
                    props: NativeProps::Video(props),
                } => drop(self.videos.insert(id, *props)),
                MountItem::Command {
                    command: Command::Seek(to),
                    ..
                } => self.seeks.push(to),
                MountItem::ScrollBy { id, dy, .. } => {
                    let applied = self.applied.entry(id).or_default();
                    *applied += 1;
                    let y = self.offsets.entry(id).or_default();
                    *y += dy.0;
                    self.core
                        .set_scroll_offset(id, point(Points(0.0), Points(*y)), *applied);
                }
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { x, y, .. },
                } => {
                    let applied = self.applied.entry(id).or_default();
                    *applied += 1;
                    self.offsets.insert(id, y.0);
                    self.core.set_scroll_offset(id, point(x, y), *applied);
                }
                MountItem::Delete { id } => {
                    self.props.remove(&id);
                    self.text.remove(&id);
                    self.images.remove(&id);
                    self.videos.remove(&id);
                    self.fills.remove(&id);
                    self.applied.remove(&id);
                }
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

    fn asks_nothing(&mut self) {
        self.look();
        let asked = self.asked.recv_timeout(Duration::from_millis(100));
        assert!(asked.is_err(), "nothing more is drawn");
    }

    /// Answers `asked`, once the shell has taken it in.
    fn answer(&mut self, asked: Asked, drawn: Drawn) {
        asked.answer.send(drawn).expect("the drawing waits");
        drop(asked);
        let started = Instant::now();
        while !self.woken.load(Ordering::Relaxed) {
            assert!(started.elapsed() < Duration::from_secs(10), "it lands");
            thread::sleep(Duration::from_millis(1));
        }
        self.settle();
    }

    pub(in super::super) fn tell(
        &mut self,
        tell: impl FnOnce(Conversation, Signal<bool>) + 'static,
    ) {
        self.tell.try_send(Box::new(tell)).expect("it is mounted");
        self.settle();
    }

    fn ask<R: 'static>(&mut self, ask: impl FnOnce(Conversation) -> R + 'static) -> R {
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

    fn key(&mut self, name: &'static str) {
        let mut key = KeyEvent::default();
        key.key = name.into();
        let key = EventPayload::Key(key);
        let list = self.list();
        assert!(self.core.component_event(list, EventKind::KeyDown, &key));
        self.settle();
    }

    /// One notch of the wheel over the list, down or up, which it hears before anything moves.
    fn notch(&mut self, down: f32) {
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
        let press = PressEvent {
            page_position: point(
                on.page.x + half(on.frame.size.width),
                on.page.y + half(on.frame.size.height),
            ),
            ..PressEvent::default()
        };
        self.tell(move |_, _| {
            let page = PAGE.get().expect("the mounted page");
            spawn(async move {
                page.press_at(press).await;
            });
        });
    }

    /// The scroll view of the one picture made larger, which is that picture to a screen reader.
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
    fn top(&self, words: &str) -> f32 {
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
    fn buttons(&self, label: &str) -> Vec<NodeId> {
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
fn serve(threads: &mut Threads, events: &[PageEvent], next: Option<EventId>) -> usize {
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
    of(size, size, title, ink)
}

/// A picture its box kept to a quarter of its size.
fn limited(size: [u32; 2]) -> Drawn {
    of(size.map(|side| side * 4), size, None, Ink::Own)
}

/// A drawing of `natural` units, in `size` pixels.
fn of(natural: [u32; 2], size: [u32; 2], title: Option<&str>, ink: Ink) -> Drawn {
    let [width, height] = size;
    let rgba = vec![255; bytes_of(size).try_into().unwrap()];
    Drawn::Picture(Shown {
        image: Some(ImageSrc::rgba(width, height, rgba)),
        size,
        title: title.map(str::to_owned),
        ink,
        natural: natural.map(|side| u16::try_from(side).map_or(f32::MAX, f32::from)),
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

#[test]
fn larger_draws_one_picture_at_twice_its_size_in_a_plate_that_scrolls() {
    let twice = format!("{}\n\n{}", fenced(SVG), fenced(SVG));
    let mut m = Mounted::new(&[&twice]);
    let asked = m.next();
    let usual = asked.form.fit;
    assert!(usual.admits([400, 560]) && !usual.admits([480, 1]) && !usual.admits([1, 561]));
    m.answer(asked, limited([440, 100]));
    assert_eq!(m.images.len(), 2);

    m.press("Larger");
    assert!(m.button("Smaller").is_some() && m.button("Larger").is_some());
    let asked = m.next();
    let large = asked.form.fit;
    assert!(large.admits([800, 1_120]) && !large.admits([960, 1]) && !large.admits([1, 1_121]));
    assert!(
        m.images.values().all(|size| *size == [440, 100]),
        "it waits"
    );
    m.answer(asked, limited([880, 200]));
    let mut sizes: Vec<_> = m.images.values().copied().collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [[440, 100], [880, 200]], "the other stays");

    let (&image, _) = m.images.iter().find(|(_, size)| size[0] == 880).unwrap();
    let wide = |id| m.core.measure(id).expect("it is laid out").frame.size.width;
    assert_eq!(wide(image), Points(880.0), "at its own size");
    assert_eq!(
        wide(m.parents[&image]),
        Points(904.0),
        "with room each side"
    );
    let around = std::iter::successors(Some(image), |id| m.parents.get(id).copied());
    let within = around.skip(1).map(wide).find(|width| width.0 < 880.0);
    assert!(within.is_some_and(|width| width.0 <= 480.0), "{within:?}");
    let named = m.props.values().filter(|props| {
        let name = props.accessibility.label.as_deref();
        name == Some("Diagram")
    });
    assert_eq!(named.count(), 2, "each picture is named once");
    assert!(
        m.moves_by_keys(),
        "Tab stops at a picture wider than its card"
    );

    m.press("Smaller");
    assert!(m.images.values().all(|size| *size == [440, 100]));
    m.press("Larger");
    assert!(m.images.values().any(|size| *size == [880, 200]));
    m.asks_nothing();
}

/// Draws whatever is asked for at each of `stops`, and returns the sources in order.
fn drawn_along(m: &mut Mounted, stops: impl Iterator<Item = u16>) -> Vec<String> {
    let mut sources = Vec::new();
    for y in stops {
        m.scroll_to(f32::from(y));
        m.look();
        while let Ok(asked) = m.asked.recv_timeout(Duration::from_millis(50)) {
            sources.push(asked.source.clone());
            m.answer(asked, limited([440, 30]));
            m.look();
        }
    }
    sources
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
    assert_eq!(drawn_along(&mut m, (0..2_000).step_by(50)), sources);
}

#[test]
fn larger_draws_however_many_pictures_the_list_keeps_mounted() {
    let words = "Some words in a paragraph that goes on for a while. ".repeat(8);
    let (mut m, _) = twelve(&words);
    let down = (0..7_000).step_by(100);
    drawn_along(&mut m, down.clone().rev());
    drawn_along(&mut m, down.clone());
    drawn_along(&mut m, down.rev());
    m.press("Larger");
    let asked = m.next();
    assert!(asked.form.fit.admits([800, 1]), "twice the box");
    m.answer(asked, limited([880, 60]));
    assert!(m.images.values().any(|size| *size == [880, 60]));
}

/// `lines` of text, a paragraph each, from "Line `from`" on.
fn lines(from: usize, lines: usize) -> String {
    let lines = (from..from + lines).map(|n| format!("Line {n} of it."));
    lines.collect::<Vec<_>>().join("\n\n")
}

/// A picture so large in bytes that another only fits once it is gone.
const WIDE: [u32; 2] = [65_000, 100];

/// Scrolls on from `at` until the text holding `words` is `down` points under the list's top, and
/// returns where that is.
fn bring(m: &mut Mounted, at: f32, words: &str, down: f32) -> f32 {
    let list = m.core.measure(m.list()).unwrap().page.y.0;
    let at = at + m.top(words) - list - down;
    m.scroll_to(at);
    at
}

#[test]
fn a_picture_that_gives_up_its_room_moves_nothing_being_read() {
    let second = SVG.replace("40", "50");
    let answer = format!("{}\n\n{}\n\n{}", fenced(SVG), lines(0, 30), fenced(&second));
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, limited(WIDE));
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
    m.answer(asked, limited([440, 30]));
    assert_eq!(m.top("Line 28 "), before);

    m.scroll_to(0.0);
    let asked = m.next();
    assert!(!asked.source.contains("50"), "it is drawn again once seen");
    m.answer(asked, limited(WIDE));
    assert!(m.images.values().any(|size| *size == WIDE));
}

/// Two cards of one diagram share its picture, but not what becomes of their plates.
#[test]
fn an_empty_plate_that_cannot_be_drawn_is_code_in_its_own_card() {
    let twice = [fenced(SVG), lines(0, 30), fenced(SVG), lines(30, 30)].join("\n\n");
    let mut m = Mounted::new(&[&twice, &fenced(&SVG.replace("40", "50"))]);
    m.scroll_to(0.0);
    let asked = m.next();
    m.answer(asked, limited(WIDE));
    let at = bring(&mut m, 0.0, "Line 59 ", 150.0);
    let asked = m.next();
    assert!(asked.source.contains("50"));
    assert!(
        m.images.values().eq(&[[1, 1], [1, 1]]),
        "both gave up theirs"
    );
    m.answer(asked, limited([440, 30]));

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
fn past(m: &Mounted, button: NodeId) -> f32 {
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
fn low(m: &mut Mounted, label: &str) {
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
    m.answer(asked, limited([440, 100]));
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
    low(&mut m, "Larger");
    m.press("Larger");
    assert!((below(&m, "Smaller") + 10.0).abs() < 0.5, "not drawn yet");
    let asked = m.next();
    m.answer(asked, limited([880, 200]));
    assert!((below(&m, "Smaller") + RING_REACH).abs() < 0.5);

    m.press("Smaller");
    let still = m.offsets.clone();
    m.press("Larger");
    assert!(below(&m, "Smaller") <= -RING_REACH);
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

/// Mutations: leave the wheel over Latest to the page around it; move by the last notch only.
#[test]
fn a_wheel_over_latest_moves_the_conversation_as_one_beside_it_does() {
    SHORT.set(true);
    let (mut m, _) = drawn_low("Show code");
    let latest = m.button("Latest ↓").expect("Latest shows");
    let slot = m.parents[&latest];
    let from = m.top("Line 9 ");
    let at = point(Points(10.0), Points(10.0));
    for _ in 0..2 {
        let by = WheelDelta::Lines(point(0.0, -1.0));
        let notch = EventPayload::Wheel(WheelEvent::new(at, at, by, Modifiers::default()));
        assert!(m.core.component_event(slot, EventKind::Wheel, &notch));
    }
    m.settle();
    assert!((m.top("Line 9 ") - from - 32.0).abs() < 0.5);
}

#[test]
fn a_reader_who_moves_on_is_left_there_when_the_larger_picture_lands() {
    let answer = [lines(0, 10), fenced(SVG), lines(10, 30)].join("\n\n");
    let mut m = Mounted::new(&[&answer]);
    m.scroll_to(0.0);
    bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    m.answer(asked, limited([440, 100]));
    low(&mut m, "Larger");
    m.press("Larger");
    let asked = m.next();
    m.key("PageUp");
    let left = m.offsets.clone();
    m.answer(asked, limited([880, 200]));
    assert_eq!(m.offsets, left);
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
        m.answer(asked, limited([440, 100]));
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

#[test]
fn the_code_shows_its_button_while_a_larger_picture_is_still_to_come() {
    let (mut m, _) = drawn_low("Larger");
    m.press("Larger");
    let _asked = m.next();
    m.press("Show code");
    assert!((below(&m, "Show picture") + RING_REACH).abs() < 0.5);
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
    m.answer(asked, limited([440, 100]));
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
    m.answer(asked, limited([440, 100]));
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
    m.tap("Larger");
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
fn a_row_comes(m: &mut Mounted) {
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
        m.answer(asked, limited([440, 40]));
    }
    m.press("Larger");
    let asked = m.next();
    m.tell(|c, _| c.pictures.turn((RowKey::Event(EventId(1)), 1)));
    let list = m.list();
    let end = |m: &Mounted| m.core.measure(m.list()).unwrap().page.y.0;
    assert!(m.top("Smaller") < end(&m), "the pressed button is above");
    let before = m.offsets[&list];
    m.answer(asked, limited([880, 80]));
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
    m.answer(asked, limited(WIDE));
    let at = bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    assert!(asked.source.contains("50"));
    assert!(
        m.images.values().eq(&[[1, 1]]),
        "the first gave up its room"
    );
    m.answer(asked, limited(WIDE));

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
    m.answer(asked, limited(WIDE));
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
    m.answer(asked, limited([60, 30]));
    let at = bring(&mut m, 0.0, "Line 9 ", 0.0);
    let asked = m.next();
    m.answer(asked, limited(WIDE));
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
    m.answer(asked, limited([440, 30]));
    let button = m.button("Show code").unwrap();
    m.core.set_states(button, FOCUSED);
    m.settle();
    drawn_along(&mut m, (0..2_000).step_by(50));
    assert!(m.props.contains_key(&button), "the focus has its button");
}

#[test]
fn a_picture_drawn_larger_stands_in_for_the_usual_one_only_at_the_usual_size() {
    let tall = |size| of([300, 1_050], size, None, Ink::Own);
    let twice = format!("{}\n\n{}", fenced(SVG), fenced(SVG));
    let mut m = Mounted::new(&[&twice]);
    let asked = m.next();
    m.answer(asked, tall([160, 560]));
    m.scroll_to(0.0);
    m.press("Larger");
    let asked = m.next();
    m.answer(asked, tall([300, 1_050]));
    let heights = |m: &Mounted| {
        let height = |id: &NodeId| {
            m.core
                .measure(*id)
                .expect("it is laid out")
                .frame
                .size
                .height
        };
        let mut heights: Vec<_> = m.images.keys().map(|id| height(id).0).collect();
        heights.sort_unstable_by(f32::total_cmp);
        heights
    };
    assert_eq!(heights(&m), [560.0, 1_050.0]);
    assert!(!m.moves_by_keys(), "Tab passes one that fits its card");

    m.core.set_viewport(Size::new(Points(470.0), Points(300.0)));
    m.settle();
    assert!(m.images.values().all(|size| *size == [300, 1_050]));
    assert_eq!(heights(&m), [560.0, 1_050.0], "until each is drawn again");
    m.press("Smaller");
    assert_eq!(heights(&m), [560.0, 560.0]);
    let asked = m.next();
    assert!(!asked.form.fit.admits([1, 561]));
    m.answer(asked, Drawn::Refused);
    assert_eq!(heights(&m), [560.0, 560.0], "and when it can't be");
    assert!(m.button("Larger").is_none() && m.button("Smaller").is_none());
}

/// A Mac takes the focus off a view told it can't have it, even when it can again at once.
#[test]
fn a_wide_picture_drawn_again_never_stops_taking_the_focus() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, limited([440, 100]));
    m.press("Larger");
    let asked = m.next();
    m.answer(asked, limited([880, 200]));
    let area = m.larger();
    assert!(m.moves_by_keys());

    m.focusable.clear();
    m.core.set_viewport(Size::new(Points(440.0), Points(300.0)));
    m.settle();
    let asked = m.next();
    m.answer(asked, limited([760, 172]));
    assert!(m.images.values().any(|size| *size == [760, 172]));
    assert_eq!(m.larger(), area, "the same view");
    let told = m.focusable.iter().filter(|(id, _)| *id == area);
    assert!(told.clone().all(|(_, can)| *can), "{told:?}");
    assert!(m.moves_by_keys());
}

#[test]
fn only_a_shown_picture_its_box_limits_can_be_larger() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    assert_eq!(m.button("Larger"), None, "code has no size");
    m.answer(asked, picture([40, 20], None));
    assert_eq!(m.button("Larger"), None, "it is at its own size");

    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, picture([280, 560], None));
    assert_eq!(m.button("Larger"), None, "it only happens to fill its box");

    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    m.answer(asked, limited([440, 100]));
    assert!(m.button("Larger").is_some());
    m.press("Show code");
    assert_eq!(m.button("Larger"), None);
}

#[test]
fn a_picture_that_cannot_grow_goes_back_to_its_usual_size() {
    for failed in [|| Drawn::Refused, || Drawn::Unknown] {
        let mut m = Mounted::new(&[&fenced(SVG)]);
        let asked = m.next();
        m.answer(asked, limited([440, 100]));
        for _ in 0..3 {
            m.press("Larger");
            let asked = m.next();
            m.answer(asked, failed());
            assert!(m.images.values().eq(&[[440, 100]]));
            assert!(m.button("Larger").is_some() && m.button("Smaller").is_none());
            m.asks_nothing();
        }

        m.core.set_viewport(Size::new(Points(400.0), Points(300.0)));
        m.settle();
        let asked = m.next();
        assert!(!asked.form.fit.admits([400, 1]), "it is still drawn");
        m.answer(asked, limited([340, 80]));
        assert!(m.images.values().eq(&[[340, 80]]));
    }
}

#[test]
fn nothing_grows_once_the_worker_is_given_up_on() {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let asked = m.next();
    m.answer(asked, limited([440, 100]));
    for _ in 0..3 {
        let asked = m.next();
        m.answer(asked, Drawn::Unknown);
    }
    m.asks_nothing();
    assert_eq!(m.images.len(), 1);
    assert!(m.button("Show code").is_some() && m.button("Larger").is_none());
}

#[test]
fn a_larger_picture_is_its_usual_size_after_leaving_and_coming_back() {
    let mut m = Mounted::new(&[&fenced(SVG)]);
    let asked = m.next();
    let usual = asked.form;
    m.answer(asked, limited([440, 100]));
    m.press("Larger");
    let out = m.next();
    m.tell(|conversation, _| {
        let here = conversation.chat.with(|chat| chat.stretch());
        assert!(conversation.pictures.follow((here.0, Some(ThreadId(9)))));
        assert!(conversation.pictures.follow(here));
    });
    m.answer(out, limited([880, 200]));
    assert!(m.images.is_empty());
    assert_eq!(m.next().form, usual);
}

fn boxed(side: u32) -> Form {
    Form {
        fit: Fit::new([side, side], 1.0).unwrap(),
        ink: Ink::Own,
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
    let form = Form { fit, ink: Ink::Day };
    let drawn = draw(CHART, form, &cancelled);
    assert!(matches!(drawn, Drawn::Unknown), "a cancel refuses nothing");
    for (source, ink) in [
        ("<svg><script/></svg>", Ink::Own),
        ("sequenceDiagram\nA->>B: hello", Ink::Day),
    ] {
        let drawn = draw(source, Form { fit, ink }, &Cancel::new());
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
