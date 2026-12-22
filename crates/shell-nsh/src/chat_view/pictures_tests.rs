//! A settled conversation mounted with a drawing the test answers by hand.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::SystemTime;

use async_channel::Receiver;
use kumochi_protocol::message::{
    DataToBrain, DataToShell, EventId, PageEvent, PageEventKind, PageOf, ThreadId,
};
use kumochi_shell_core::threads::chat::Reading;
use nsh_core::element::{
    Component, IntoElement, JsEvent, NoEvent, Root, Scope, effect, element_ref,
};
use nsh_core::geometry::{Points, Size, point};
use nsh_core::platform::Appearance;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId,
    PressEvent, ViewProps,
};

use super::super::{Conversation, content};
use super::*;
use crate::platform::shell::chat::{Chat, Host, Input, Visit};

const SVG: &str = "<svg viewBox=\"0 0 40 20\"><rect/></svg>";
const CHART: &str = "flowchart LR\nA --> B";
const MAIN: ThreadId = ThreadId(1);

fn fenced(source: &str) -> String {
    format!("```svg\n{source}\n```")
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
type Fixture = (Chat, Option<Draw>, Receiver<Told>);

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
}

impl Component for App {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (chat, draw, told) = FIXTURE.take().expect("one mounted conversation");
        let conversation = Conversation::with_pictures(chat, Pictures::new(draw));
        let active = signal(true);
        spawn(async move {
            while let Ok(tell) = told.recv().await {
                tell(conversation, active);
            }
        });
        let visit = signal(None);
        effect(move || visit.set(Some(Visit::new(Host::Panel(1)))));
        content(
            conversation,
            element_ref(),
            move || active.get(),
            visit,
            |_, _| {},
            || {},
            nsh_core::element::computed(|| true),
        )
    }
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    clock: Clock,
    _time: ClockGuard,
    woken: Arc<AtomicBool>,
    asked: mpsc::Receiver<Asked>,
    tell: async_channel::Sender<Told>,
    props: HashMap<NodeId, Box<ViewProps>>,
    text: HashMap<NodeId, String>,
    parents: HashMap<NodeId, NodeId>,
    images: HashMap<NodeId, [u32; 2]>,
    applied: HashMap<NodeId, u32>,
}

impl Mounted {
    /// The conversation of `answers`, oldest first, with its list at the top.
    fn new(answers: &[&str]) -> Self {
        Self::drawing(answers, Some)
    }

    /// The same, with the pictures `switch` leaves on.
    fn drawing(answers: &[&str], switch: fn(Draw) -> Option<Draw>) -> Self {
        let chat = Chat::default();
        chat.fixture_update(|threads, runs| {
            runs.settings(MAIN);
            threads.connected();
            threads.show_for(Some(MAIN));
            for message in threads.requests() {
                if let DataToBrain::PageRequest {
                    request,
                    page: PageOf::Events { thread, .. },
                } = message
                {
                    let events = (1..).zip(answers).map(|(id, text)| PageEvent {
                        id: EventId(id),
                        created_ms: 0,
                        run: None,
                        kind: PageEventKind::AssistantText,
                        text: (*text).to_owned(),
                        cut: false,
                    });
                    let mut events: Vec<_> = events.collect();
                    events.reverse();
                    let page = DataToShell::Page {
                        request,
                        thread,
                        events,
                        next: None,
                    };
                    threads.receive(page, 1);
                }
            }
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
        FIXTURE.replace(Some((chat, switch(draw), told)));
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(480.0), Points(300.0)));
        let woken = Arc::new(AtomicBool::default());
        let wake = Arc::clone(&woken);
        core.set_task_notify(Arc::new(move || wake.store(true, Ordering::Relaxed)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<App>(|| ()));
        let mut mounted = Self {
            core,
            clock,
            _time: time,
            woken,
            asked,
            tell,
            props: HashMap::new(),
            text: HashMap::new(),
            parents: HashMap::new(),
            images: HashMap::new(),
            applied: HashMap::new(),
        };
        mounted.settle();
        mounted
    }

    fn settle(&mut self) {
        for _ in 0..60 {
            self.woken.store(false, Ordering::Relaxed);
            self.core.run_component_tasks();
            let batch = self.core.commit();
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            if batch.is_none()
                && events.is_empty()
                && !self.core.wants_frame()
                && !self.woken.load(Ordering::Relaxed)
            {
                return;
            }
            for item in batch.into_iter().flat_map(|batch| batch.items) {
                match item {
                    MountItem::ViewProps { id, props } => {
                        self.props.insert(id, props);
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
                    MountItem::ScrollBy { id, .. }
                    | MountItem::Command {
                        id,
                        command: Command::ScrollTo { .. },
                    } => *self.applied.entry(id).or_default() += 1,
                    MountItem::Delete { id } => {
                        self.props.remove(&id);
                        self.text.remove(&id);
                        self.images.remove(&id);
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
            if self.core.wants_frame() {
                self.core.run_frame(nsh_core::time::now());
            }
        }
        panic!("the conversation did not settle");
    }

    /// Lets every card look at where it is.
    fn look(&mut self) {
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

    fn tell(&mut self, tell: impl FnOnce(Conversation, Signal<bool>) + 'static) {
        self.tell.try_send(Box::new(tell)).expect("it is mounted");
        self.settle();
    }

    fn scroll_to(&mut self, y: f32) {
        self.tell(|conversation, _| conversation.reading.set(Reading::Paused));
        let list = self.list();
        let applied = self.applied.get(&list).copied().unwrap_or_default();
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

    fn says(&self, words: &str) -> bool {
        self.text.values().any(|text| text.contains(words))
    }

    fn named(&self, role: AccessibilityRole, name: &str) -> Option<NodeId> {
        self.props.iter().find_map(|(&id, props)| {
            let seen = &props.accessibility;
            (seen.role == role && seen.label.as_deref() == Some(name)).then_some(id)
        })
    }

    fn press(&mut self, button: &str) {
        let id = self.button(button).expect("the button shows");
        let press = EventPayload::Press(PressEvent::default());
        assert!(self.core.component_event(id, EventKind::Press, &press));
        self.settle();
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

    /// The button reading `label`, which must be a stop for Tab.
    fn button(&self, label: &str) -> Option<NodeId> {
        let (&words, _) = self.text.iter().find(|(_, text)| *text == label)?;
        let around = std::iter::successors(Some(words), |id| self.parents.get(id).copied());
        let button = |id: &NodeId| {
            let props = self.props.get(id);
            props.is_some_and(|p| p.accessibility.role == AccessibilityRole::Button)
        };
        let id = around.into_iter().find(button).expect("a button reads it");
        assert!(self.props[&id].focus_stop(true), "Tab stops at {label}");
        Some(id)
    }
}

fn picture([width, height]: [u32; 2], title: Option<&str>) -> Drawn {
    Drawn::Picture(Shown {
        image: ImageSrc::rgba(
            width,
            height,
            vec![255; bytes_of([width, height]).try_into().unwrap()],
        ),
        size: [width, height],
        title: title.map(str::to_owned),
        ink: Ink::Own,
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
    let mut m = Mounted::new(&[&format!("```mermaid\n{CHART}\n```")]);
    m.core.set_appearance(Appearance::Light);
    m.settle();
    let day = m.next();
    assert_eq!((day.source.as_str(), day.form.ink), (CHART, Ink::Day));
    m.answer(day, picture([40, 20], None));

    m.core.set_appearance(Appearance::Dark);
    let dusk = m.next();
    assert_eq!(dusk.form.ink, Ink::Dusk);
    assert_eq!(m.images.len(), 1, "the Day picture stays");
    m.answer(dusk, picture([40, 30], None));
    assert!(m.images.values().eq(&[[40, 30]]));

    m.core.set_appearance(Appearance::Light);
    m.asks_nothing();
    assert!(m.images.values().eq(&[[40, 20]]), "both are kept");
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

#[test]
fn leaving_the_conversation_ends_its_drawing_and_drops_its_pictures() {
    let other = SVG.replace("40", "50");
    let mut m = Mounted::new(&[&fenced(SVG), &fenced(&other)]);
    let first = m.next();
    m.answer(first, picture([40, 20], None));
    let out = m.next();
    assert_eq!(m.images.len(), 1);

    m.tell(|conversation, _| conversation.pictures.clear());
    assert!(m.images.is_empty());
    assert!(out.cancel.cancelled(), "the worker is ended");
    m.answer(out, picture([50, 20], None));
    assert!(
        m.images.is_empty(),
        "an old drawing never lands in a new visit"
    );
}

fn kept(source: usize, cards: usize, size: [u32; 2]) -> Kept {
    let Drawn::Picture(shown) = picture(size, None) else {
        unreachable!("a picture");
    };
    Kept {
        source: source.to_string().into(),
        form: Form {
            fit: Fit::new([1, 1], 1.0).unwrap(),
            ink: Ink::Own,
        },
        shown: Some(shown),
        cards,
        wanted: false,
        used: source.try_into().unwrap(),
    }
}

fn left(store: &[Kept]) -> Vec<&str> {
    store.iter().map(|kept| &*kept.source).collect()
}

#[test]
fn room_drops_the_picture_unseen_longest_and_never_one_on_a_card() {
    let mut store = Vec::new();
    store.extend((0..MOST).map(|n| kept(n, usize::from(n == 0), [1, 1])));
    assert!(room(&mut store));
    let mut names = left(&store);
    names.sort_unstable();
    assert_eq!(names, ["0", "2", "3", "4", "5", "6", "7"]);
    assert!(room(&mut store), "seven leave room for one");
    assert_eq!(store.len(), MOST - 1);

    for kept in &mut store {
        kept.cards = 1;
    }
    store.push(kept(9, 1, [1, 1]));
    assert!(!room(&mut store), "every picture is on a card");
    assert_eq!(store.len(), MOST);
}

#[test]
fn room_counts_bytes_with_the_largest_picture_still_to_come() {
    assert_eq!((LARGEST, MOST_BYTES), (8_000_000, 33_554_432));
    let spare = (MOST_BYTES - LARGEST) / 4;
    let mut store = Vec::new();
    store.push(kept(0, 1, [spare, 1]));
    assert!(room(&mut store), "exactly full");
    store.push(kept(1, 1, [1, 1]));
    assert!(!room(&mut store), "one pixel over");
}

#[test]
fn a_source_the_check_refuses_starts_no_worker() {
    let draw = in_worker().expect("this test's executable");
    let fit = Fit::new([10, 10], 1.0).unwrap();
    for (source, ink) in [
        ("<svg><script/></svg>", Ink::Own),
        ("sequenceDiagram\nA->>B: hello", Ink::Day),
    ] {
        let drawn = draw(source, Form { fit, ink }, &Cancel::new());
        assert!(matches!(drawn, Drawn::Refused), "{source}");
    }
}
