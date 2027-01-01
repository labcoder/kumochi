use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{
    DataToBrain, DataToShell, DeliveryProof, DockPosition, EventId, HeldScreen, HistoryFailure,
    HistoryFailureCause, PageEvent, PageEventKind, PageOf, Phase, RunId, ScreenClass, ThreadId,
    ThreadKind, ThreadRow,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces, Tab};
use kumochi_shell_core::runs::Runs;
use kumochi_shell_core::threads::{
    HistoryAnchor, MainHistoryInvalidation, Threads,
    chat::{Answer, Edges, Reading},
};
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::color::{black, transparent_black};
use nsh_core::element::{
    Accessible, Component, Element, ElementRef, Environment, IntoElement, JsEvent, NoEvent,
    ParentElement, ReaderScrollEvent, Root, Scope, Signal, Styled, computed, effect, element_ref,
    signal, spawn, view, when,
};
use nsh_core::geometry::{Point, deg, point, px};
use nsh_core::keymap::Keystroke;
use nsh_core::platform::{InputModality, Os};
use nsh_core::scroll::{self, ScrollHost, ScrollState};
use nsh_core::tailwind::state;
use nsh_core::{
    AccessibilityRole, AttributedText, Command, Core, EventKind, EventPayload, Gradient,
    GradientKind, KeyEvent, ListScrollPosition, LiveRegion, MountItem, NodeId, PayloadValue,
    PointerEvents, Points, PressEvent, Size, ViewProps,
};
use nsh_platform_windows::DWriteTextEngine;

use super::{Chat, Conversation, Input, Moves, Visit, content};
use crate::platform::Host as _;
use crate::platform::shell::chat::Host;
use crate::platform::shell::tests::settings_at;
use crate::platform::surface_view::HostKind;
use kumochi_shell_core::threads::chat::Connected;

const MAIN: ThreadId = ThreadId(2);

fn open_main(threads: &mut Threads, runs: &mut Runs) {
    let LinkEvent::Settings { mut view, .. } = settings_at(1, DockPosition::default()) else {
        unreachable!("settings_at gives settings");
    };
    view.main_thread = MAIN;
    runs.settings(MAIN);
    threads.connected();
    threads.set_settings(view);
    threads.show_for(Some(MAIN));
}
/// The edges of the list a look found in view.
const INSIDE: Edges = Edges {
    older: false,
    newer: false,
};
const START: Edges = Edges {
    older: true,
    newer: false,
};
const END: Edges = Edges {
    older: false,
    newer: true,
};
const BOTH: Edges = Edges {
    older: true,
    newer: true,
};

fn unspoken_bits(ids: &[u32]) -> [u64; kumochi_shell_core::speaker::SEGMENT_WORDS] {
    let mut bits = [0; kumochi_shell_core::speaker::SEGMENT_WORDS];
    for &id in ids {
        let id = usize::try_from(id).expect("test segment id");
        bits[id / 64] |= 1_u64 << (id % 64);
    }
    bits
}

fn kumo_names(m: &Mounted) -> Vec<String> {
    let mut names: Vec<String> = m
        .props
        .values()
        .filter(|p| !p.accessibility.hidden)
        .filter_map(|p| p.accessibility.label.as_deref())
        .filter(|label| label.starts_with("Kumo: "))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

fn writing_name(m: &Mounted, id: NodeId) -> Option<Arc<str>> {
    let append = &m.props[&id].accessibility;
    assert!(
        append.hidden,
        "the append label is not exposed independently"
    );
    assert_eq!(
        kumo_names(m),
        [append.label.as_deref().expect("the cached append name")],
        "only the grouped Text exposes the live name"
    );
    append.label.clone()
}

enum Change {
    Publish,
    Active(bool),
    Open(bool),
    UseSecond,
    UseFirst,
    /// Whether the box's chip takes a press.
    Picks(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frames {
    Advance,
    Hold,
}

#[derive(Clone, Copy)]
enum Geometry {
    Available,
    Unavailable,
}

struct Fixture {
    chat: Chat,
    changes: Receiver<Change>,
    inputs: Sender<Input>,
    two_lists: bool,
    connections: Rc<Cell<u32>>,
}

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
    /// Mounts the conversation at its least height's rules, with Latest over its end.
    static SHORT: Cell<bool> = const { Cell::new(false) };
}

struct App;

fn fixture_list(
    conversation: Conversation,
    field: ElementRef,
    host: Host,
    active: impl Fn() -> bool + Copy + 'static,
    inputs: Sender<Input>,
    connections: Rc<Cell<u32>>,
    picks: Signal<bool>,
) -> impl IntoElement {
    let visit = signal(None::<Visit>);
    effect(move || visit.set(active().then(|| Visit::new(host))));
    let (history, recovery) = content(
        conversation,
        field,
        active,
        visit,
        move |_, input| {
            inputs.try_send(input).expect("mounted input receiver");
        },
        move || connections.set(connections.get() + 1),
        (
            Moves {
                manage_usage: computed(|| true),
                pick_model: computed(move || picks.get()),
            },
            if SHORT.take() {
                crate::platform::typing_view::Room::fixture_short()
            } else {
                crate::platform::typing_view::Room::fixture()
            },
            match host {
                Host::Panel(_) => HostKind::Panel,
                Host::Window(_) => HostKind::Window,
            },
        ),
    );
    view().size_full().flex_col().child(history).child(recovery)
}

impl Component for App {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let Fixture {
            chat,
            changes,
            inputs,
            two_lists,
            connections,
        } = FIXTURE.take().expect("one mounted conversation");
        crate::platform::shortcut::report_keys(crate::platform::Os::REPORT);
        let conversation = Conversation::new(chat);
        let field = element_ref();
        let (active, open) = (signal(true), signal(true));
        let (second, picks) = (signal(false), signal(true));
        spawn(async move {
            while let Ok(change) = changes.recv().await {
                match change {
                    Change::Publish => conversation.changed(),
                    Change::Active(value) => active.set(value),
                    Change::Open(value) => open.set(value),
                    Change::UseSecond => second.set(true),
                    Change::UseFirst => second.set(false),
                    Change::Picks(value) => picks.set(value),
                }
            }
        });
        let (primary, opened) = (inputs.clone(), Rc::clone(&connections));
        view()
            .size_full()
            .relative()
            .child(
                view()
                    .accessible(true)
                    .label("Message box")
                    .element_ref(&field),
            )
            .child(when(
                move || open.get(),
                move || {
                    fixture_list(
                        conversation,
                        field,
                        Host::Panel(1),
                        move || active.get() && !second.get(),
                        primary.clone(),
                        Rc::clone(&opened),
                        picks,
                    )
                },
            ))
            .children(two_lists.then(|| {
                let [Some(Effect::ShowWindow { generation, .. }), ..] =
                    Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Chat))
                else {
                    panic!("a window was asked");
                };
                view()
                    .absolute()
                    .left(Points(0.0))
                    .top(Points(0.0))
                    .size_full()
                    .child(fixture_list(
                        conversation,
                        field,
                        Host::Window(generation),
                        move || second.get(),
                        inputs,
                        connections,
                        picks,
                    ))
            }))
    }
}

fn request(threads: &mut Threads, expected: &PageOf) -> u32 {
    let mut request = None;
    for message in threads.requests() {
        let DataToBrain::PageRequest { request: id, page } = message else {
            panic!("unexpected request");
        };
        if matches!(page, PageOf::Threads { .. }) {
            threads.receive(
                DataToShell::ThreadList {
                    request: id,
                    threads: vec![ThreadRow {
                        id: MAIN,
                        title: String::new(),
                        updated_ms: 0,
                        kind: ThreadKind::Main,
                        choice: None,
                        task: None,
                        last_line: String::new(),
                        app: None,
                    }],
                    next: None,
                },
                1,
            );
        } else {
            assert_eq!(&page, expected, "requested history page and cursor");
            assert_eq!(request.replace(id), None, "only one history page requested");
        }
    }
    request.expect("one event page")
}

fn reply(threads: &mut Threads, expected: &PageOf, ids: RangeInclusive<u64>, next: Option<u64>) {
    let request = request(threads, expected);
    receive_history(threads, request, ids, next);
}

fn receive_history(
    threads: &mut Threads,
    request: u32,
    ids: RangeInclusive<u64>,
    next: Option<u64>,
) {
    receive_kind(threads, request, ids, next, &PageEventKind::User);
}

fn receive_kind(
    threads: &mut Threads,
    request: u32,
    ids: RangeInclusive<u64>,
    next: Option<u64>,
    kind: &PageEventKind,
) {
    threads.receive(
        DataToShell::Page {
            request,
            thread: MAIN,
            events: ids
                .rev()
                .map(|id| PageEvent {
                    id: EventId(id),
                    created_ms: 0,
                    run: None,
                    kind: kind.clone(),
                    text: if id == 1000 {
                        "A tall message, read passage by passage. ".repeat(90)
                    } else {
                        format!("Row {id} with text that wraps at a narrow width.")
                    },
                    cut: false,
                    written: false,
                })
                .collect(),
            next: next.map(EventId),
        },
        1,
    );
}

fn older(before: Option<u64>) -> PageOf {
    PageOf::Events {
        thread: MAIN,
        before: before.map(EventId),
    }
}

/// Latest's slot at 100% text.
const LATEST_SLOT: f32 = 36.0;

struct Mounted {
    core: Core<DWriteTextEngine>,
    props: HashMap<NodeId, Box<ViewProps>>,
    parents: HashMap<NodeId, NodeId>,
    text: HashMap<NodeId, Arc<AttributedText>>,
    /// Each view's opacity, background colour and hidden state, as last mounted.
    styles: HashMap<NodeId, (f32, u32, bool)>,
    /// Each view's mask gradients, as last mounted.
    masks: HashMap<NodeId, Vec<Gradient>>,
    content_sizes: HashMap<NodeId, Size<Points>>,
    scroll_behavior: HashMap<NodeId, Box<nsh_core::ScrollBehavior>>,
    saw_latest: bool,
    applied: HashMap<NodeId, u32>,
    chat: Chat,
    changes: Sender<Change>,
    inputs: Receiver<Input>,
    connections: Rc<Cell<u32>>,
    woken: Arc<AtomicBool>,
    /// Each node a Focus command went to, in order.
    focused: Vec<NodeId>,
}

impl Mounted {
    fn new(pages: u64) -> Self {
        Self::ending_at(pages, 250)
    }

    fn ending_at(pages: u64, newest: u64) -> Self {
        Self::mount::<false>(pages, newest)
    }

    fn mount<const TWO_LISTS: bool>(pages: u64, newest: u64) -> Self {
        let chat = Chat::default();
        chat.fixture_update(|threads, runs| {
            open_main(threads, runs);
            for i in 0..pages {
                let first = newest - 49 - 50 * i;
                if i != 0 {
                    threads.older_events();
                }
                reply(
                    threads,
                    &older((i != 0).then_some(first + 50)),
                    first..=first + 49,
                    Some(first),
                );
            }
        });
        chat.fixture_input(&Input::Enter);
        Self::from_chat::<TWO_LISTS>(chat)
    }

    fn from_chat<const TWO_LISTS: bool>(chat: Chat) -> Self {
        let (changes, feed) = async_channel::unbounded();
        let (send, inputs) = async_channel::unbounded();
        let connections = Rc::new(Cell::new(0));
        FIXTURE.replace(Some(Fixture {
            chat: chat.clone(),
            changes: feed,
            inputs: send,
            two_lists: TWO_LISTS,
            connections: Rc::clone(&connections),
        }));
        let mut core = Core::new(
            DWriteTextEngine::default(),
            Size::new(Points(480.0), Points(240.0)),
        );
        let woken = Arc::new(AtomicBool::default());
        let wake = Arc::clone(&woken);
        core.set_task_notify(Arc::new(move || wake.store(true, Ordering::Relaxed)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.set_environment(Environment {
            os: Os::Windows,
            ..Environment::default()
        });
        core.mount_root(&Root::new::<App>(|| ()));
        let mut mounted = Self {
            core,
            props: HashMap::new(),
            parents: HashMap::new(),
            text: HashMap::new(),
            styles: HashMap::new(),
            masks: HashMap::new(),
            content_sizes: HashMap::new(),
            scroll_behavior: HashMap::new(),
            saw_latest: false,
            applied: HashMap::new(),
            chat,
            changes,
            inputs,
            connections,
            woken,
            focused: Vec::new(),
        };
        mounted.settle();
        mounted
    }

    fn settle(&mut self) {
        self.flush(Frames::Advance);
    }

    /// The next input the list sent. The headings before it are applied in their place: each
    /// carries only where the reader moved toward. Coming near an edge is passed over: it loads
    /// early and says nothing of where the reader is.
    fn sent(&mut self) -> Result<Input, async_channel::TryRecvError> {
        loop {
            match self.inputs.try_recv() {
                Ok(heading @ Input::Heading(_)) => self.chat.fixture_input(&heading),
                Ok(Input::Nearing(..)) => {}
                sent => return sent,
            }
        }
    }

    /// Whether the list sent nothing but headings.
    fn quiet(&mut self) -> bool {
        self.sent().is_err()
    }

    fn flush(&mut self, frames: Frames) {
        self.flush_with_mounts(frames, |_| {});
    }

    fn flush_with_mounts(&mut self, frames: Frames, mut apply: impl FnMut(&MountItem)) {
        for _ in 0..24 {
            self.woken.store(false, Ordering::Relaxed);
            self.core.run_component_tasks();
            let batch = self.core.commit();
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            if batch.is_none()
                && events.is_empty()
                && (frames == Frames::Hold || !self.core.wants_frame())
                && !self.woken.load(Ordering::Relaxed)
            {
                return;
            }
            for item in batch.into_iter().flat_map(|b| b.items) {
                apply(&item);
                match item {
                    MountItem::Insert { child, parent, .. } => {
                        self.parents.insert(child, parent);
                    }
                    MountItem::Remove { id } => {
                        self.parents.remove(&id);
                    }
                    MountItem::ViewProps { id, props } => {
                        self.props.insert(id, props);
                    }
                    MountItem::ViewStyle { id, style } => {
                        self.styles
                            .insert(id, (style.opacity, style.background_color.0, style.hidden));
                        self.masks.insert(
                            id,
                            style
                                .effects
                                .as_ref()
                                .map_or_else(Vec::new, |e| e.mask_images.clone()),
                        );
                    }
                    MountItem::Text { id, text, .. } => {
                        self.saw_latest |=
                            matches!(text.text.as_str(), "Latest ↓" | "Kumo is answering ↓");
                        self.text.insert(id, text);
                    }
                    MountItem::ScrollContent { id, size } => {
                        self.content_sizes.insert(id, size);
                    }
                    MountItem::ScrollBehavior { id, behavior } => {
                        self.scroll_behavior.insert(id, behavior);
                    }
                    MountItem::ScrollBy { id, .. }
                    | MountItem::Command {
                        id,
                        command: Command::ScrollTo { .. },
                    } => {
                        *self.applied.entry(id).or_default() += 1;
                    }
                    MountItem::Command {
                        id,
                        command: Command::Focus,
                    } => self.focused.push(id),
                    MountItem::AccessibilityLabel { id, label } => {
                        self.props
                            .get_mut(&id)
                            .expect("mounted props")
                            .accessibility
                            .label = label;
                    }
                    MountItem::Delete { id } => {
                        self.props.remove(&id);
                        self.masks.remove(&id);
                        self.text.remove(&id);
                        self.content_sizes.remove(&id);
                        self.applied.remove(&id);
                        self.parents.remove(&id);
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
            if frames == Frames::Advance && self.core.wants_frame() {
                self.core.run_frame(nsh_core::time::now());
            }
        }
        panic!("conversation did not settle");
    }

    fn change(&mut self, change: Change) {
        self.changes
            .try_send(change)
            .expect("mounted change receiver");
        self.settle();
    }

    fn list(&self) -> NodeId {
        let mut lists = self
            .props
            .keys()
            .copied()
            .filter(|&id| self.core.list_scroll_position(id).is_some());
        let list = lists.next().expect("mounted virtual list");
        let Some(other) = lists.next() else {
            return list;
        };
        assert!(lists.next().is_none(), "no third list");
        [list, other]
            .into_iter()
            .find(|id| {
                self.props[id]
                    .native_id
                    .as_deref()
                    .is_some_and(|id| !id.starts_with("chat:0:"))
            })
            .expect("one active conversation list")
    }

    fn position(&self) -> ListScrollPosition {
        self.core
            .list_scroll_position(self.list())
            .expect("list viewport")
    }

    fn end(&self) -> f32 {
        let list = self.list();
        self.content_sizes[&list].height.0
            - self
                .core
                .measure(list)
                .expect("mounted list")
                .frame
                .size
                .height
                .0
    }

    /// The first cell in view: how far its top is above the list's, and its size.
    fn first_row(&self) -> (Points, Size<Points>, Points) {
        let list = self.list();
        let viewport = self.core.measure(list).expect("mounted viewport");
        let cell = self
            .parents
            .iter()
            .filter_map(|(&id, &parent)| {
                if parent != list {
                    return None;
                }
                let bounds = self.core.measure(id)?;
                let top = bounds.page.y.0 - viewport.page.y.0;
                (bounds.frame.size.height.0 > 0.0
                    && top < viewport.frame.size.height.0
                    && top + bounds.frame.size.height.0 > 0.0)
                    .then_some(bounds)
            })
            .min_by(|a, b| a.page.y.0.total_cmp(&b.page.y.0))
            .expect("gesture crosses a mounted list cell");
        let inset = viewport.page.y - cell.page.y;
        (inset, cell.frame.size, cell.frame.origin.y + inset)
    }

    fn physical_sample(&self) -> ReaderScrollEvent {
        let list = self.list();
        let viewport = self.core.measure(list).expect("mounted viewport");
        let host = self.props[&list]
            .native_id
            .as_deref()
            .expect("marked conversation host");
        let (.., y) = self.first_row();
        ReaderScrollEvent {
            scope: self.scroll_behavior[&list]
                .reader_scope
                .expect("mounted reader"),
            offset_installed: false,
            geometry_available: true,
            host: host.to_owned(),
            row: None,
            size: viewport.frame.size,
            content_size: self.content_sizes[&list],
            offset: point(Points(0.0), y),
            delta: point(Points(0.0), Points(0.0)),
        }
    }

    fn sample_to(&mut self, y: f32) -> ReaderScrollEvent {
        let prior = self.physical_sample().offset.y;
        self.move_to(y);
        self.settle();
        let mut sample = self.physical_sample();
        sample.delta.y = sample.offset.y - prior;
        sample
    }

    fn move_to(&mut self, y: f32) {
        let list = self.list();
        self.core.set_scroll_offset(
            list,
            point(Points(0.0), Points(y)),
            self.applied.get(&list).copied().unwrap_or_default(),
        );
    }

    fn unmarked_gesture(&mut self, dy: f32, geometry: Geometry) {
        let sample = self.unmarked_sample(dy, geometry);
        self.native_reader(sample);
    }

    fn unmarked_sample(&self, dy: f32, geometry: Geometry) -> ReaderScrollEvent {
        let mut sample = self.physical_sample();
        sample.geometry_available = matches!(geometry, Geometry::Available);
        if !sample.geometry_available {
            sample.size = Size::default();
            sample.content_size = Size::default();
        }
        sample.delta.y = Points(dy);
        sample.offset.y += Points(dy);
        sample
    }

    fn native_reader(&mut self, sample: ReaderScrollEvent) {
        let list = self.list();
        let applied = self.applied.get(&list).copied().unwrap_or_default();
        assert!(
            self.core.reader_scrolled(list, applied, sample),
            "the ordered reader sample reaches the mounted list"
        );
    }

    fn scroll(&mut self, y: f32) {
        let sample = self.sample_to(y);
        self.native_reader(sample);
    }

    fn reading(&mut self, expected: Edges) -> HistoryAnchor {
        self.settle();
        let mut input = self
            .sent()
            .expect("list reported its measured reading position");
        let mut edge_at_anchor = expected;
        if let Input::Scrolled(_, Reading::Paused, edge) = input {
            assert_eq!(
                edge, expected,
                "an unmarked cell still reports the reader's edge"
            );
            self.chat.fixture_input(&input);
            input = self.sent().expect("remeasured the unmarked cell");
            edge_at_anchor = INSIDE;
        }
        let Input::Scrolled(_, Reading::At(at), edge) = input else {
            panic!("expected an anchored scroll");
        };
        assert_eq!(
            edge, edge_at_anchor,
            "edge measured at the reported position"
        );
        assert!(self.quiet(), "no duplicate reading for this scroll");
        self.chat.fixture_input(&input);
        at
    }

    fn accept_stale_pause(&mut self) {
        let input = self
            .sent()
            .expect("a stale sample pauses before any fresh measurement");
        let Input::Scrolled(mapping, reading, edge) = input else {
            panic!("a stale sample must report paused reader intent");
        };
        let current = self.chat.read(|_, rows, _| rows.mapping());
        assert_eq!(
            (mapping, reading, edge),
            (current, Reading::Paused, INSIDE),
            "pause the current history without requesting a page"
        );
        assert!(self.quiet(), "no anchor until fresh geometry arrives");
        self.chat.fixture_input(&input);
    }

    fn stale_size_reading(&mut self, sample: ReaderScrollEvent, at: Edges) -> HistoryAnchor {
        let before = self.position();
        self.native_reader(sample);
        assert_ne!(
            self.position(),
            before,
            "same identity installs its offset before handling a stale size"
        );
        self.accept_stale_pause();
        let measured = self.reading(at);
        self.assert_at(measured);
        measured
    }
    fn assert_at(&self, at: HistoryAnchor) {
        let p = self.position();
        // The single day divider precedes this fixture's chronological messages.
        let first = self
            .chat
            .read(|threads, _, _| threads.events.last().expect("oldest event").id.0);
        assert_eq!(
            first + u64::from(p.index),
            at.event.0 + 1,
            "first visible message"
        );
        assert!(
            (p.offset.0 - at.offset).abs() <= 1.0,
            "depth: {} instead of {}",
            p.offset.0,
            at.offset
        );
    }

    fn window(&self) -> (u64, u64) {
        self.chat.read(|threads, _, _| {
            (
                threads.events.last().expect("nonempty history window").id.0,
                threads.events[0].id.0,
            )
        })
    }

    /// The height left to the slow turn's line by whatever holds it in the list.
    fn slow_line_room(&self) -> f32 {
        let list = self.list();
        let (&line, _) = (self.text.iter())
            .find(|(_, text)| text.text == SLOW_LINE)
            .expect("the line's text");
        std::iter::successors(Some(line), |id| self.parents.get(id).copied())
            .take_while(|&id| id != list)
            .filter_map(|id| self.core.measure(id))
            .map(|bounds| bounds.frame.size.height.0)
            .fold(f32::INFINITY, f32::min)
    }

    fn words(&self) -> Vec<&str> {
        let mut words: Vec<_> = self
            .text
            .iter()
            .filter_map(|(&id, text)| {
                (!text.text.is_empty() && self.core.measure(id).is_some())
                    .then_some(text.text.as_str())
            })
            .collect();
        words.sort_unstable();
        words
    }

    /// The mounted text node whose words contain `needle`.
    fn word(&self, needle: &str) -> NodeId {
        self.text
            .iter()
            .find_map(|(&id, text)| {
                (!text.text.is_empty()
                    && self.core.measure(id).is_some()
                    && text.text.contains(needle))
                .then_some(id)
            })
            .unwrap_or_else(|| panic!("no mounted text has {needle:?}"))
    }

    /// `node` and each ancestor above it, nearest first.
    fn above(&self, node: NodeId) -> Vec<NodeId> {
        let mut chain = vec![node];
        while let Some(parent) = self.parents.get(chain.last().expect("a node")) {
            chain.push(*parent);
        }
        chain
    }

    /// The nearest ancestor `a` shares with `b`.
    fn shared(&self, a: NodeId, b: NodeId) -> NodeId {
        let above = self.above(b);
        self.above(a)
            .into_iter()
            .find(|node| above.contains(node))
            .expect("a mounted tree reaches one root")
    }

    fn button(&self, label: &str) -> Option<NodeId> {
        let mut path = Vec::new();
        self.text.iter().find_map(|(&id, text)| {
            if text.text != label || self.core.measure(id).is_none() {
                return None;
            }
            self.core.key_path(id, &mut path);
            path.iter().copied().find(|id| {
                self.props
                    .get(id)
                    .is_some_and(|p| p.accessibility.role == AccessibilityRole::Button)
            })
        })
    }

    /// The mounted control with this accessible name.
    fn control(&self, label: &str) -> Option<NodeId> {
        self.props.iter().find_map(|(&id, p)| {
            (p.accessibility.role == AccessibilityRole::Button
                && p.accessibility.label.as_deref() == Some(label)
                && self.core.measure(id).is_some())
            .then_some(id)
        })
    }

    /// The node with this accessible name, whatever its role.
    fn control_labelled(&self, label: &str) -> NodeId {
        self.props
            .iter()
            .find_map(|(&id, p)| (p.accessibility.label.as_deref() == Some(label)).then_some(id))
            .expect("the named node is mounted")
    }

    fn press_node(&mut self, node: NodeId) {
        assert!(
            self.core.component_event(
                node,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default())
            ),
            "the mounted control handles the press"
        );
        self.settle();
    }

    /// The opacity and pointer of the view that holds a Copy (a view never given props takes
    /// pointers), and the row group around its message.
    fn copy_row(&self, copy: NodeId) -> (f32, PointerEvents, NodeId) {
        let row = self.parents[&copy];
        let group = self.parents[&self.parents[&row]];
        let pointer = self
            .props
            .get(&row)
            .map_or(PointerEvents::Auto, |p| p.pointer_events);
        (self.styles[&row].0, pointer, group)
    }

    /// The fill behind a message's words, found by the message's name.
    fn bubble(&self, name: &str) -> u32 {
        let words = self
            .props
            .iter()
            .find_map(|(&id, p)| (p.accessibility.label.as_deref() == Some(name)).then_some(id))
            .expect("the message is mounted");
        self.styles[&self.parents[&words]].1
    }

    fn focus_stops(&self) -> Vec<NodeId> {
        self.props
            .iter()
            .filter_map(|(&id, props)| {
                (self.core.measure(id).is_some()
                    && props.focus_stop(self.core.listens(id, EventKind::Press)))
                .then_some(id)
            })
            .collect()
    }

    fn press(&mut self, label: &str) {
        assert!(
            self.core.component_event(
                self.button(label).expect("named button is mounted"),
                EventKind::Press,
                &EventPayload::Press(PressEvent::default())
            ),
            "the mounted conversation button handles the press"
        );
        self.settle();
    }

    fn key(&mut self, name: &'static str) {
        let mut key = KeyEvent::default();
        key.key = name.into();
        assert!(
            self.core
                .component_event(self.list(), EventKind::KeyDown, &EventPayload::Key(key)),
            "the focused list handles {name}"
        );
        self.settle();
    }

    /// One wheel notch on the mounted list, toward older history when `dy` is negative.
    fn notch(&mut self, dy: f32) {
        let wheel = nsh_core::WheelEvent::new(
            point(px(10.0), px(10.0)),
            point(px(10.0), px(10.0)),
            nsh_core::WheelDelta::Lines(point(0.0, dy)),
            nsh_core::keymap::Modifiers::default(),
        );
        assert!(
            self.core
                .component_event(self.list(), EventKind::Wheel, &EventPayload::Wheel(wheel)),
            "the mounted list takes the wheel"
        );
        apply_reader_inputs(self);
    }

    fn selected_message(&self) -> &str {
        let list = self.list();
        let target = self.props[&list]
            .accessibility
            .active_descendant
            .expect("list identifies its message cursor");
        let mut path = Vec::new();
        self.core.key_path(target, &mut path);
        assert!(
            path.contains(&list) && self.core.measure(target).is_some(),
            "active descendant is a mounted child of the list"
        );
        let selected: Vec<_> = self
            .props
            .iter()
            .filter_map(|(&id, p)| p.accessibility.state.selected.then_some(id))
            .collect();
        assert_eq!(selected, [target], "only the active descendant is selected");
        self.props[&target]
            .accessibility
            .label
            .as_deref()
            .expect("selected message has a name")
    }

    fn tall_row_height(&self) -> f32 {
        self.row_height("You: A tall message")
    }

    /// The left and right edges of what shows of the text in the list that starts with `opening`.
    fn across(&self, opening: &str) -> [f32; 2] {
        let list = self.list();
        let at = self
            .text
            .iter()
            .filter(|(_, text)| text.text.starts_with(opening))
            .find_map(|(&id, _)| {
                let mut path = vec![id];
                self.core.key_path(id, &mut path);
                let inside = path.iter().position(|&node| node == list)?;
                path.truncate(inside);
                Some(path)
            })
            .unwrap_or_else(|| panic!("{opening} is mounted"));
        at.into_iter()
            .fold([0.0, f32::INFINITY], |[left, right], node| {
                let at = self.core.measure(node).expect("laid out");
                let start = at.page.x.0;
                [left.max(start), right.min(start + at.frame.size.width.0)]
            })
    }

    /// The height of the mounted row whose label starts with `said`.
    fn row_height(&self, said: &str) -> f32 {
        let list = self.list();
        let named = |p: &ViewProps| {
            p.accessibility
                .label
                .as_deref()
                .is_some_and(|l| l.starts_with(said))
        };
        let cell = self
            .props
            .iter()
            .filter(|(_, p)| named(p))
            .find_map(|(&text, _)| {
                let mut path = Vec::new();
                self.core.key_path(text, &mut path);
                Some(path.windows(2).find(|pair| pair[1] == list)?[0])
            })
            .expect("the message is mounted in the list that shows");
        self.core
            .measure(cell)
            .expect("cell frame")
            .frame
            .size
            .height
            .0
    }
}

#[test]
fn paging_from_either_mounted_edge_evicts_the_opposite_edge_without_moving_the_reader() {
    let mut m = Mounted::new(4);
    assert_eq!(m.window(), (51, 250));
    m.scroll(0.0);
    let at = m.reading(START);
    assert_eq!(at.event, EventId(51));
    let before = seen_at(&m, "Row 51 with");
    m.chat.fixture_update(|threads, _| {
        reply(threads, &older(Some(51)), 1..=50, None);
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (1, 200));
    assert_kept(&m, "Row 51 with", before);

    m.scroll(m.end());
    let at = m.reading(END);
    assert!((151..=200).contains(&at.event.0));
    m.chat.fixture_update(|threads, _| {
        reply(
            threads,
            &PageOf::EventsAfter {
                thread: MAIN,
                after: EventId(200),
            },
            201..=250,
            None,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (51, 250));
    m.assert_at(at);
}

#[test]
fn a_writing_reply_mounts_every_body_revision_but_names_it_on_the_accessibility_clock() {
    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    let run = RunId(7);
    let append = |mounted: &mut Mounted, delta: &'static str| {
        mounted.chat.fixture_update(|_, runs| {
            runs.apply_state(run, MAIN, Phase::Answering, None);
            runs.apply_data(
                DataToShell::AssistantText {
                    run,
                    delta: delta.into(),
                },
                1,
            );
        });
        mounted.change(Change::Publish);
    };
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    append(&mut mounted, "First reply");
    let id = mounted
        .props
        .iter()
        .find_map(|(&id, p)| {
            p.native_id
                .as_deref()
                .filter(|tag| tag.starts_with("nsh:append:"))
                .map(|_| id)
        })
        .expect("the live text is mounted");
    let named = |m: &Mounted, body: &str| {
        m.props[&id]
            .accessibility
            .label
            .as_deref()
            .is_some_and(|name| name.ends_with(body))
    };
    assert!(named(&mounted, "First reply"));
    let first = Arc::clone(&mounted.text[&id]);
    append(&mut mounted, " 🙂");
    assert_eq!(&mounted.text[&id].text, "First reply 🙂\u{fffc}");
    assert_eq!(&first.text, "First reply\u{fffc}");
    assert!(named(&mounted, "First reply"));
    clock.advance_to(clock.now() + Duration::from_millis(500));
    mounted.flush(Frames::Hold);
    assert!(named(&mounted, "First reply 🙂"));
    append(&mut mounted, " immediately");
    assert!(named(&mounted, "First reply 🙂"));
    assert!(
        mounted
            .core
            .component_event(id, EventKind::Focus, &EventPayload::None)
    );
    mounted.flush(Frames::Hold);
    assert!(named(&mounted, "First reply 🙂 immediately"));
}

/// While speech paces a reply, its reveals change the text but not the name a screen reader
/// reads, even when the reveal completes the text; once speech opens the run, the whole text is
/// named again. An ordinary gap between segments doesn't count as a skip.
#[test]
fn a_paced_reply_is_not_announced_until_speech_opens_it() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "One. Two.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 9,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    let id = mounted
        .props
        .iter()
        .find_map(|(&id, p)| {
            p.native_id
                .as_deref()
                .filter(|tag| tag.starts_with("nsh:append:"))
                .map(|_| id)
        })
        .expect("the live text is mounted");
    let name = |m: &Mounted| writing_name(m, id);
    let frontier = |m: &mut Mounted,
                    started: Option<u32>,
                    finished: Option<u32>,
                    silent: bool,
                    unspoken: &[u32]| {
        m.chat.fixture_update(|_, runs| {
            runs.frontier(
                Frontier {
                    run,
                    started: started.map(SegmentId),
                    finished: finished.map(SegmentId),
                    silent,
                    heard: false,
                    unspoken: unspoken_bits(unspoken),
                },
                Instant::now(),
            );
        });
        m.change(Change::Publish);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        m.flush(Frames::Hold);
    };
    assert_eq!(name(&mounted), Some("Kumo: ".into()));
    frontier(&mut mounted, Some(0), None, false, &[]);
    assert_eq!(&mounted.text[&id].text, "One. \u{fffc}");
    assert_eq!(
        name(&mounted),
        Some("Kumo: ".into()),
        "a paced reveal is not announced"
    );
    frontier(&mut mounted, Some(0), Some(0), false, &[]);
    assert_eq!(
        name(&mounted),
        Some("Kumo: ".into()),
        "an ordinary gap between segments isn't a skip"
    );
    frontier(&mut mounted, Some(1), Some(0), false, &[]);
    assert_eq!(&mounted.text[&id].text, "One. Two.\u{fffc}");
    assert_eq!(
        name(&mounted),
        Some("Kumo: ".into()),
        "a reveal that completes the text is still not announced"
    );
    frontier(&mut mounted, Some(1), Some(1), false, &[0]);
    assert_eq!(
        name(&mounted),
        Some("Kumo: One. ".into()),
        "only the segment with no audio is named"
    );
    frontier(&mut mounted, None, None, true, &[]);
    assert_eq!(
        name(&mounted),
        Some("Kumo: One. Two.".into()),
        "the whole reply is named once speech opens it"
    );
}

/// A part of the reply speech already paced names as the live row does: quiet while pacing
/// hides it, and its shown text once speech opens the run. A stored part (one before a work
/// row) is named by its own shown text, not by its paced rich document.
#[test]
fn a_stored_part_is_named_by_what_was_shown() {
    use kumochi_protocol::message::{SegmentId, Tool, Work};
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "First. ".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 7,
            },
            DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            },
            DataToShell::AssistantText {
                run,
                delta: "Second.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 14,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    let frontier = |m: &mut Mounted,
                    started: Option<u32>,
                    finished: Option<u32>,
                    silent: bool,
                    unspoken: &[u32]| {
        m.chat.fixture_update(|_, runs| {
            runs.frontier(
                Frontier {
                    run,
                    started: started.map(SegmentId),
                    finished: finished.map(SegmentId),
                    silent,
                    heard: false,
                    unspoken: unspoken_bits(unspoken),
                },
                Instant::now(),
            );
        });
        m.change(Change::Publish);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        m.flush(Frames::Hold);
    };
    frontier(&mut mounted, Some(0), None, false, &[]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: "],
        "the stored part holds at the speaker while the live part has no text yet"
    );
    frontier(&mut mounted, Some(1), Some(0), false, &[]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: ", "Kumo: "],
        "every part holds at the speaker even with the whole reply shown"
    );
    frontier(&mut mounted, Some(1), Some(1), false, &[0]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: ", "Kumo: First."],
        "only the stored part with no audio is named"
    );
    frontier(&mut mounted, None, None, true, &[]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: First.", "Kumo: Second."],
        "opening the run names each part by its whole text"
    );
}

/// A stored part of the paced reply is named by its drawn text, not its Markdown source, when
/// its segment had no audio. The live part stays at the speaker.
#[test]
fn a_silent_stored_part_is_named_by_its_drawn_text() {
    use kumochi_protocol::message::{SegmentId, Tool, Work};
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "**First.** ".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 11,
            },
            DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            },
            DataToShell::AssistantText {
                run,
                delta: "Second.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 18,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    let frontier = |m: &mut Mounted,
                    started: Option<u32>,
                    finished: Option<u32>,
                    silent: bool,
                    unspoken: &[u32]| {
        m.chat.fixture_update(|_, runs| {
            runs.frontier(
                Frontier {
                    run,
                    started: started.map(SegmentId),
                    finished: finished.map(SegmentId),
                    silent,
                    heard: false,
                    unspoken: unspoken_bits(unspoken),
                },
                Instant::now(),
            );
        });
        m.change(Change::Publish);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        m.flush(Frames::Hold);
    };
    frontier(&mut mounted, Some(1), Some(1), false, &[0]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: ", "Kumo: First."],
        "the stored part names its drawn words, without the marks"
    );
    frontier(&mut mounted, None, None, true, &[]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: First.", "Kumo: Second."],
        "opening the run names each part"
    );

    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
    });
    mounted.change(Change::Publish);
    mounted.key("ArrowUp");
    assert_eq!(mounted.selected_message(), "Kumo: Second.");
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: " **At last.**".into(),
            },
            1,
        );
    });
    mounted.change(Change::Publish);
    assert!(mounted.words().contains(&"Second. At last."));
    assert_eq!(mounted.selected_message(), "Kumo: Second. At last.");
    mounted.key("ArrowUp");
    assert_eq!(mounted.selected_message(), "Kumo: First.");
}

/// A stored part with both spoken and unspoken segments names only the unspoken drawn words,
/// even when a mark spans the boundary.
#[test]
fn a_mixed_stored_part_names_only_its_unspoken_drawn_text() {
    use kumochi_protocol::message::{SegmentId, Tool, Work};
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "First. **Second. Third.**".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 7,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 17,
            },
            DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            },
            DataToShell::AssistantText {
                run,
                delta: "Fourth.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(2),
                text_end: 31,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    let frontier = |m: &mut Mounted, unspoken: &[u32]| {
        m.chat.fixture_update(|_, runs| {
            runs.frontier(
                Frontier {
                    run,
                    started: Some(SegmentId(2)),
                    finished: Some(SegmentId(2)),
                    silent: false,
                    heard: false,
                    unspoken: unspoken_bits(unspoken),
                },
                Instant::now(),
            );
        });
        m.change(Change::Publish);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        m.flush(Frames::Hold);
    };
    frontier(&mut mounted, &[1]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: ", "Kumo: Second. "],
        "only the unspoken sentence is named, with its mark applied"
    );
    frontier(&mut mounted, &[0, 1]);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: ", "Kumo: First. Second. "],
        "a silent-bit change updates the same part without more text"
    );
    mounted.chat.disconnected();
    mounted.change(Change::Publish);
    assert_eq!(kumo_names(&mounted), Vec::<String>::new());
}

/// A silent segment keeps its text in the name when later speech starts, and a later silent
/// segment adds only its own text. An ordinary gap changes nothing.
#[test]
fn a_coalesced_skip_does_not_reannounce_later_speech() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "One. Two. Three.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 10,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(2),
                text_end: 16,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    let id = mounted
        .props
        .iter()
        .find_map(|(&id, p)| {
            p.native_id
                .as_deref()
                .filter(|tag| tag.starts_with("nsh:append:"))
                .map(|_| id)
        })
        .expect("the live text is mounted");
    let name = |m: &Mounted| writing_name(m, id);
    let frontier = |m: &mut Mounted, started: u32, finished: u32, unspoken: &[u32]| {
        m.chat.fixture_update(|_, runs| {
            runs.frontier(
                Frontier {
                    run,
                    started: Some(SegmentId(started)),
                    finished: Some(SegmentId(finished)),
                    silent: false,
                    heard: false,
                    unspoken: unspoken_bits(unspoken),
                },
                Instant::now(),
            );
        });
        m.change(Change::Publish);
        clock.advance_to(clock.now() + Duration::from_millis(500));
        m.flush(Frames::Hold);
    };
    frontier(&mut mounted, 1, 1, &[0]);
    assert_eq!(name(&mounted), Some("Kumo: One. ".into()));
    frontier(&mut mounted, 1, 1, &[0]);
    assert_eq!(
        name(&mounted),
        Some("Kumo: One. ".into()),
        "an ordinary gap changes nothing"
    );
    frontier(&mut mounted, 1, 2, &[0, 2]);
    assert_eq!(&mounted.text[&id].text, "One. Two. Three.\u{fffc}");
    assert_eq!(
        name(&mounted),
        Some("Kumo: One. Three.".into()),
        "a later silent segment adds only its own text"
    );
}

/// `RunEnd` before the shell polls the frontier opens the run, so the whole reply is named and a
/// later frontier cannot hide it again.
#[test]
fn an_end_before_the_frontier_poll_names_the_whole_reply() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "One. Two.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 9,
            },
            DataToShell::RunEnd { run },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    mounted.chat.fixture_update(|_, runs| {
        runs.frontier(
            Frontier {
                run,
                started: Some(SegmentId(1)),
                finished: Some(SegmentId(1)),
                silent: false,
                heard: false,
                unspoken: unspoken_bits(&[0, 1]),
            },
            Instant::now(),
        );
    });
    mounted.change(Change::Publish);
    clock.advance_to(clock.now() + Duration::from_millis(500));
    mounted.flush(Frames::Hold);
    let names = kumo_names(&mounted);
    assert_eq!(names, ["Kumo: One. Two."]);
}

/// A stored history reply keeps its own drawn name while a live reply is paced; only the live
/// rows follow the unspoken ranges.
#[test]
fn a_history_reply_keeps_its_drawn_name_while_a_live_reply_is_paced() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(1000),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::AssistantText,
                    text: "**Old.**".into(),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "One. Two.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 9,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    mounted.chat.fixture_update(|_, runs| {
        runs.frontier(
            Frontier {
                run,
                started: Some(SegmentId(1)),
                finished: Some(SegmentId(1)),
                silent: false,
                heard: false,
                unspoken: unspoken_bits(&[0]),
            },
            Instant::now(),
        );
    });
    mounted.change(Change::Publish);
    clock.advance_to(clock.now() + Duration::from_millis(500));
    mounted.flush(Frames::Hold);
    assert_eq!(
        kumo_names(&mounted),
        ["Kumo: Old.", "Kumo: One. "],
        "history keeps its drawn name and the live row names only its silent segment"
    );
}

/// A segment that finishes without starting had no audio, so the voice never says its text:
/// the name gives the shown text back while the run stays paced. An ordinary gap doesn't.
#[test]
fn a_silent_segment_names_its_shown_text() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    let run = RunId(7);
    mounted.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: "One. Two.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(1),
                text_end: 9,
            },
        ] {
            runs.apply_data(message, 1);
        }
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);
    let id = mounted
        .props
        .iter()
        .find_map(|(&id, p)| {
            p.native_id
                .as_deref()
                .filter(|tag| tag.starts_with("nsh:append:"))
                .map(|_| id)
        })
        .expect("the live text is mounted");
    let state = |m: &Mounted| {
        m.chat.read(|_, _, shown| {
            let shown = shown.expect("the run shows");
            (
                shown.pacing.paced(),
                shown.pacing.unspoken().collect::<Vec<_>>(),
                m.props[&id].accessibility.label.clone(),
            )
        })
    };
    let frontier =
        |m: &mut Mounted, started: Option<u32>, finished: Option<u32>, unspoken: &[u32]| {
            m.chat.fixture_update(|_, runs| {
                runs.frontier(
                    Frontier {
                        run,
                        started: started.map(SegmentId),
                        finished: finished.map(SegmentId),
                        silent: false,
                        heard: false,
                        unspoken: unspoken_bits(unspoken),
                    },
                    Instant::now(),
                );
            });
            m.change(Change::Publish);
            clock.advance_to(clock.now() + Duration::from_millis(500));
            m.flush(Frames::Hold);
        };
    frontier(&mut mounted, Some(0), Some(0), &[]);
    assert_eq!(
        state(&mounted),
        (true, vec![], Some("Kumo: ".into())),
        "an ordinary gap between segments isn't a skip"
    );
    frontier(&mut mounted, Some(0), Some(1), &[1]);
    assert_eq!(&mounted.text[&id].text, "One. Two.\u{fffc}");
    assert_eq!(
        state(&mounted),
        (
            true,
            std::iter::once(5..9).collect::<Vec<_>>(),
            Some("Kumo: Two.".into())
        ),
        "only the segment with no audio gives its text back, still paced"
    );
}

#[test]
fn a_paced_drawing_line_names_only_the_silent_text_on_the_grouped_row() {
    use kumochi_protocol::message::SegmentId;
    use kumochi_shell_core::speaker::Frontier;

    let mut mounted = Mounted::new(0);
    let run = RunId(7);
    let line = format!("{}é", "猫".repeat(341));
    mounted.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 997..=999, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::ReplySpeech { run, spoken: true },
            DataToShell::AssistantText {
                run,
                delta: line.clone().into(),
            },
            DataToShell::ReplyUnsegmented {
                run,
                text_start: 0,
                text_end: 1025,
            },
            DataToShell::AssistantText {
                run,
                delta: "\n\nGo.".into(),
            },
            DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 1030,
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs.frontier(
            Frontier {
                run,
                started: Some(SegmentId(0)),
                finished: Some(SegmentId(0)),
                silent: false,
                heard: true,
                unspoken: unspoken_bits(&[]),
            },
            Instant::now(),
        );
    });
    mounted.change(Change::Publish);
    mounted.flush(Frames::Hold);

    mounted.chat.read(|_, _, shown| {
        let shown = shown.expect("the reply is shown");
        assert!(shown.pacing.paced());
        assert_eq!(shown.part(0).0, format!("{line}\n\nGo."));
    });
    assert_eq!(kumo_names(&mounted), [format!("Kumo: {line}")]);
}

#[test]
fn day_labels_follow_the_local_date_across_midnight() {
    let noon = SystemTime::UNIX_EPOCH + Duration::from_hours(12);
    let clock = nsh_core::time::Clock::manual(noon);
    let _time = clock.enter();
    let mut mounted = Mounted::new(0);
    mounted
        .chat
        .fixture_update(|threads, _| reply(threads, &older(None), 1..=1, None));
    mounted.change(Change::Publish);
    let at = |m: &mut Mounted, seconds: u64| {
        clock.advance_to(clock.now() + Duration::from_secs(seconds));
        m.flush(Frames::Hold);
        m.text
            .values()
            .map(|t| t.text.clone())
            .filter(|t| ["Today", "Yesterday", "Jan 1, 1970"].contains(&t.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(at(&mut mounted, 0), ["Today"]);
    assert_eq!(at(&mut mounted, 12 * 3_600 - 1), ["Today"]);
    assert_eq!(at(&mut mounted, 1), ["Yesterday"]);
    mounted.change(Change::Open(false));
    assert_eq!(at(&mut mounted, 24 * 3_600), [""; 0]);
    mounted.change(Change::Open(true));
    assert_eq!(at(&mut mounted, 0), ["Jan 1, 1970"]);
}

#[test]
fn a_writing_reply_keeps_one_width_while_it_grows() {
    let mut mounted = Mounted::new(0);
    let run = RunId(7);
    let width = |mounted: &mut Mounted, delta: &'static str, expected: &str| {
        mounted.chat.fixture_update(|_, runs| {
            runs.apply_state(run, MAIN, Phase::Answering, None);
            runs.apply_data(
                DataToShell::AssistantText {
                    run,
                    delta: delta.into(),
                },
                1,
            );
        });
        mounted.change(Change::Publish);
        let mut live = mounted
            .text
            .iter()
            .filter_map(|(&id, text)| text.text.strip_suffix('\u{fffc}').map(|words| (id, words)));
        let (id, words) = live.next().expect("the live text is mounted");
        assert_eq!(words, expected);
        assert!(live.next().is_none(), "one writing caret");
        if expected == "Hi" {
            assert!(
                mounted.props[&id]
                    .native_id
                    .as_deref()
                    .is_some_and(|tag| tag.starts_with("nsh:append:"))
            );
        }
        mounted
            .core
            .measure(id)
            .expect("live text frame")
            .frame
            .size
            .width
    };
    mounted.chat.fixture_update(|threads, _| {
        reply(threads, &older(None), 997..=999, None);
    });
    // A retained preparation is reused only at the width it was laid out at.
    let short = width(&mut mounted, "Hi", "Hi");
    assert_eq!(
        width(
            &mut mounted,
            "\n- a longer second line",
            "• a longer second line"
        ),
        short
    );
}

#[test]
fn reading_above_a_growing_answer_survives_resize_tab_leave_and_host_replacement() {
    let mut m = Mounted::new(1);
    m.scroll(543.0);
    let at = m.reading(INSIDE);
    assert!(at.offset > 1.0 && (202..240).contains(&at.event.0));
    m.assert_at(at);
    for delta in ["first words", " and more words ".repeat(100).as_str()] {
        m.chat.fixture_update(|_, runs| {
            runs.apply_state(RunId(1), MAIN, Phase::Answering, None);
            runs.apply_data(
                DataToShell::AssistantText {
                    run: RunId(1),
                    delta: delta.into(),
                },
                1,
            );
        });
        m.change(Change::Publish);
        assert!(m.chat.writing());
        m.assert_at(at);
    }
    let old_width = m.sample_to(320.0);
    m.move_to(0.0);
    m.core.set_viewport(Size::new(Points(216.0), Points(240.0)));
    m.settle();
    m.assert_at(at);
    let at = m.stale_size_reading(old_width, INSIDE);

    let reused = m.list();
    let late = m.sample_to(120.0);
    m.change(Change::Active(false));
    assert!(!m.core.reader_scrolled(
        reused,
        m.applied.get(&reused).copied().unwrap_or_default(),
        late.clone()
    ));
    m.settle();
    assert!(m.quiet(), "an inactive tab reported a scroll");
    m.press("Kumo is answering ↓");
    m.change(Change::Active(true));
    m.assert_at(at);
    assert_eq!(m.list(), reused, "tab return reuses the native list node");
    let position = m.position();
    assert_ne!(late.offset.y, m.physical_sample().offset.y);
    assert!(!m.core.reader_scrolled(
        reused,
        m.applied.get(&reused).copied().unwrap_or_default(),
        late
    ));
    m.settle();
    assert!(
        m.quiet(),
        "a previous tab visit cannot change reader intent"
    );
    assert_eq!(
        m.position(),
        position,
        "the rejected sample cannot install its offset on the reused node"
    );
    let old_host = m.list();
    let stale = m.sample_to(110.0);
    m.change(Change::Open(false));
    m.change(Change::Open(true));
    assert_ne!(m.list(), old_host);
    assert!(!m.core.reader_scrolled(old_host, 0, stale));
    m.settle();
    assert!(m.quiet(), "a retired host reported a scroll");
    m.assert_at(at);

    m.scroll(m.end());
    m.settle();
    assert!(
        m.props.values().any(|p| p
            .accessibility
            .label
            .as_deref()
            .is_some_and(|label| label.contains("first words and more words"))),
        "returning to the end exposes the answer that grew while we read above"
    );
}

#[test]
fn a_second_mounted_list_restores_the_anchor_and_rejects_the_departed_scope() {
    let mut m = Mounted::mount::<true>(1, 250);
    let first = m.list();
    m.scroll(543.0);
    let anchor = m.reading(INSIDE);
    m.assert_at(anchor);
    let late = m.sample_to(110.0);
    m.change(Change::UseSecond);
    let second = m.list();
    assert_ne!(second, first);
    assert!(m.core.list_scroll_position(first).is_some());
    m.assert_at(anchor);
    for list in [first, second] {
        assert!(!m.core.reader_scrolled(
            list,
            m.applied.get(&list).copied().unwrap_or_default(),
            late.clone(),
        ));
    }
    m.settle();
    assert!(m.quiet(), "no departed scope can publish reading intent");
    m.assert_at(anchor);
}

#[test]
fn a_measurement_cannot_name_an_event_in_a_replaced_mapping() {
    let mut m = Mounted::new(1);
    m.scroll(543.0);
    let at = m.reading(INSIDE);
    let stale = m.sample_to(320.0);
    m.chat.fixture_update(|threads, _| {
        threads.older_events();
        reply(threads, &older(Some(201)), 151..=200, Some(151));
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (151, 250));
    m.assert_at(at);
    let retained = m.position();
    m.native_reader(stale);
    m.accept_stale_pause();
    m.settle();
    assert!(m.quiet(), "old mapping provides no offset to remeasure");
    assert_eq!(
        m.position(),
        retained,
        "the old mapping did not install its offset"
    );
    m.scroll(m.physical_sample().offset.y.0 - 20.0);
    let fresh = m.reading(INSIDE);
    m.assert_at(fresh);

    m.chat.fixture_update(|threads, _| {
        threads.invalidate_main_history(MAIN, MainHistoryInvalidation::CommittedClear);
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(250),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::SceneStep,
                    text: "Diagram".into(),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (250, 250));
    assert!(
        m.button("Latest ↓").is_some(),
        "losing the message on this pair must not resume following"
    );
    assert!(m.quiet(), "there is no message to remeasure");

    m.chat.disconnected();
    m.chat.fixture_update(|threads, runs| {
        open_main(threads, runs);
        reply(threads, &older(None), 201..=250, None);
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (201, 250));
    assert_eq!(
        m.button("Latest ↓"),
        None,
        "the new pair does not inherit Paused for the same thread and event IDs"
    );
    let opened = m.position();
    m.move_to(m.end());
    m.settle();
    assert_eq!(
        opened,
        m.position(),
        "the reconnect opened at its own newest message"
    );
}

#[test]
fn leaving_before_the_next_frame_keeps_the_reader_and_a_later_clamp_cannot_resume_following() {
    let mut m = Mounted::new(1);
    let sample = m.sample_to(543.0);
    let position = m.position();
    m.native_reader(sample);
    m.changes
        .try_send(Change::Active(false))
        .expect("leave tab");
    m.changes.try_send(Change::Open(false)).expect("close host");
    m.core.set_viewport(Size::new(Points(216.0), Points(240.0)));
    m.settle();
    let at = m.reading(INSIDE);
    assert_eq!(at.event, EventId(200 + u64::from(position.index)));
    assert!((at.offset - position.offset.0).abs() <= 1.0);
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    m.assert_at(at);

    let list = m.list();
    let size = Size::new(Points(216.0), Points(10_000.0));
    m.core.set_viewport(size);
    m.settle();
    assert!(
        m.end() <= 0.0,
        "the larger viewport forces a clamp to the end"
    );
    m.move_to(0.0);
    let ordinary = EventPayload::Map(vec![
        (
            "offset",
            PayloadValue::Point(point(Points(0.0), Points(0.0))),
        ),
        ("contentSize", PayloadValue::Size(m.content_sizes[&list])),
        (
            "size",
            PayloadValue::Size(m.core.measure(list).expect("resized list").frame.size),
        ),
    ]);
    m.core.component_event(list, EventKind::Scroll, &ordinary);
    m.settle();
    let input = m
        .sent()
        .expect("the reader was heading for the start, which the taller list now shows");
    assert!(
        matches!(input, Input::Scrolled(_, Reading::At(saved), BOTH) if saved == at),
        "the look keeps the reader's place"
    );
    m.chat.fixture_input(&input);
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(201)));
    });
    assert!(m.quiet(), "a platform clamp is not reader intent");
    m.core.set_viewport(Size::new(Points(216.0), Points(240.0)));
    m.settle();
    m.assert_at(at);
}

/// The raw offset `inset` points into where a list expects the tall message, which no layout has
/// shown: until its cells are bound the list can only place it by its estimate.
fn unseen_tall_message_offset(inset: f32) -> f32 {
    let mut probe = Mounted::ending_at(1, 1025);
    probe.move_to(1000.0);
    let at = probe.position();
    let rows = 25 - i16::try_from(at.index).expect("a short page");
    let y = 1000.0 + f32::from(rows) * 82.0 + inset - at.offset.0;
    probe.move_to(y);
    let at = probe.position();
    assert!(
        at.index == 25 && (at.offset.0 - inset).abs() < 0.5,
        "the estimate's place: {at:?}"
    );
    y
}

/// One raw thumb offset to there.
fn jump_into_the_unseen_tall_message(m: &mut Mounted, inset: f32) {
    let from = m.physical_sample().offset.y.0;
    m.unmarked_gesture(
        unseen_tall_message_offset(inset) - from,
        Geometry::Available,
    );
}

/// Mutation: let a reader's sample name the row an estimate puts at the list's top, or measure
/// the place before the rows it reached are laid out.
#[test]
fn a_thumb_jump_into_rows_never_shown_saves_the_place_the_list_settles_at() {
    let mut m = Mounted::ending_at(1, 1025);
    jump_into_the_unseen_tall_message(&mut m, 30.0);
    let at = m.reading(INSIDE);
    let (shown, height) = (m.position(), m.tall_row_height());
    assert!(
        shown.index == 25 && shown.offset.0 > 240.0,
        "its measured height moved the place its estimate gave: {shown:?}"
    );
    m.assert_at(at);
    m.core.set_viewport(Size::new(Points(216.0), Points(240.0)));
    m.settle();
    let narrow = m.position();
    let (before, after) = (
        shown.offset.0 / height,
        narrow.offset.0 / m.tall_row_height(),
    );
    assert!(
        narrow.index == 25 && (after - before).abs() <= 0.02,
        "narrower: {after} of the message is past, not {before}"
    );
}

/// The same jump when its sample came without the list's geometry, as input pumped while a batch
/// is applied does. Mutation: measure that sample's place at once.
#[test]
fn a_thumb_jump_without_geometry_saves_the_place_the_list_settles_at() {
    let mut m = Mounted::ending_at(1, 1025);
    let from = m.physical_sample().offset.y.0;
    m.unmarked_gesture(
        unseen_tall_message_offset(30.0) - from,
        Geometry::Unavailable,
    );
    apply_reader_inputs(&mut m);
    let shown = m.position();
    reopen_at(&mut m, 480.0);
    let reopened = m.position();
    assert!(
        shown.index == 25 && shown.offset.0 > 240.0 && reopened == shown,
        "reopened at {reopened:?}, shown {shown:?}"
    );
}

/// Mutation: save the estimated row of a sample whose cells were never bound.
#[test]
fn closing_before_a_thumb_jump_is_drawn_keeps_the_last_place_the_reader_saw() {
    let mut m = Mounted::ending_at(1, 1025);
    m.scroll(m.end() - 300.0);
    let seen = m.reading(INSIDE);
    jump_into_the_unseen_tall_message(&mut m, 30.0);
    m.changes
        .try_send(Change::Active(false))
        .expect("leave tab");
    m.changes.try_send(Change::Open(false)).expect("close host");
    apply_reader_inputs(&mut m);
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    m.assert_at(seen);
}

/// The list keeps its own offset within a platform's rounding of a report, and the reader has
/// crossed into the next row all the same. Mutation: read the sample's row at the list's offset.
#[test]
fn a_small_step_across_a_row_boundary_names_the_row_it_reached() {
    let mut m = Mounted::new(1);
    m.scroll(543.0);
    m.reading(INSIDE);
    let (inset, row, y) = m.first_row();
    m.scroll((y + row.height - inset).0 - 1.0);
    let above = m.reading(INSIDE);
    assert!(
        (above.offset - (row.height.0 - 1.0)).abs() <= 0.5,
        "a point above the boundary: {above:?}"
    );
    m.unmarked_gesture(2.0, Geometry::Available);
    let below = m.reading(INSIDE);
    assert_eq!(below.event, EventId(above.event.0 + 1), "the row under it");
    assert!(
        (below.offset - 1.0).abs() <= 0.5,
        "a point into it: {below:?}"
    );
}

/// A sample can be delivered after a row above its offset changed height with the same rows, scrolls
/// and viewport. Its row is read from the layout it is installed into, which is the one the list
/// then shows. Mutation: name the row the sample's own frames had under it.
#[test]
fn a_sample_delivered_after_the_row_over_it_grew_saves_what_the_list_shows() {
    let mut m = Mounted::new(0);
    receive_day(&mut m, None, one_day(), None);
    read_into(&mut m, 7, 2.0);
    let (inset, row, _) = m.first_row();
    let list = m.list();
    let layout = |m: &Mounted| {
        (
            m.applied.get(&list).copied(),
            m.chat.read(|_, rows, _| rows.mapping()),
        )
    };
    let taken = layout(&m);
    // Taken 3 points into the answer under the closed activity row.
    let sample = m.unmarked_sample((row.height - inset).0 + 3.0, Geometry::Available);
    press_work(&mut m);
    assert_eq!(layout(&m), taken, "only the row's height changed");
    m.native_reader(sample);
    let shown = m.position();
    assert!(
        shown.index == 7 && (shown.offset.0 - (row.height.0 + 3.0)).abs() <= 0.5,
        "the opened row now reaches under the offset: {shown:?}"
    );
    m.changes
        .try_send(Change::Active(false))
        .expect("leave tab");
    m.changes.try_send(Change::Open(false)).expect("close host");
    apply_reader_inputs(&mut m);
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    let reopened = m.position();
    assert!(
        reopened.index == 7 && (reopened.offset.0 - shown.offset.0).abs() <= 1.0,
        "reopened at {reopened:?}, shown {shown:?}"
    );
}

/// The list remembers a row's size after its cell is reused, and the window or the text can change
/// while the reader is elsewhere. Mutation: name the row of a sample from a size the list remembers.
#[test]
fn a_thumb_jump_back_into_a_row_whose_cell_was_reused_saves_the_place_it_shows() {
    for change in ["narrower", "larger text", "nothing"] {
        let mut m = Mounted::new(0);
        let mut events = one_day();
        for _ in 0..20 {
            let mut newest = events[0].clone();
            newest.id = EventId(newest.id.0 + 1);
            events.insert(0, newest);
        }
        receive_day(&mut m, None, events, None);
        open_work(&mut m, 7);
        read_into(&mut m, 7, 60.0);
        let back = m.physical_sample().offset.y.0;
        m.scroll(m.end());
        apply_reader_inputs(&mut m);
        assert!(
            !m.words().iter().any(|w| w.contains("tool call")),
            "{change}: the opened row's cell shows another row"
        );
        match change {
            "narrower" => {
                m.core.set_viewport(Size::new(Points(300.0), Points(240.0)));
                m.settle();
            }
            "larger text" => resize_text(&mut m, 1.5, Size::new(Points(480.0), Points(240.0))),
            _ => {}
        }
        apply_reader_inputs(&mut m);
        let from = m.physical_sample().offset.y.0;
        m.unmarked_gesture(back - from, Geometry::Available);
        apply_reader_inputs(&mut m);
        apply_reader_inputs(&mut m);
        let shown = m.position();
        assert_eq!(shown.index, 7, "{change}: in the opened row");
        m.change(Change::Active(false));
        m.change(Change::Open(false));
        m.change(Change::Open(true));
        m.change(Change::Active(true));
        let reopened = m.position();
        assert!(
            reopened.index == 7 && (reopened.offset.0 - shown.offset.0).abs() <= 1.0,
            "{change}: reopened at {reopened:?}, shown {shown:?}"
        );
    }
}

/// Reads up from the newest row into the tall message, to `share` of its height.
fn read_into_the_tall_message(m: &mut Mounted, share: f32) -> ListScrollPosition {
    for _ in 0..60 {
        if m.position().index == 25 {
            break;
        }
        m.scroll(m.physical_sample().offset.y.0 - 120.0);
        apply_reader_inputs(m);
    }
    assert_eq!(m.position().index, 25, "read up to the tall message");
    let deeper = share * m.tall_row_height() - m.position().offset.0;
    m.scroll(m.physical_sample().offset.y.0 + deeper);
    apply_reader_inputs(m);
    m.position()
}

/// A new list has no cell for the row it reopens in and places it by an estimate. Mutation: let
/// the list stop following the row it scrolled to before it has measured that row.
#[test]
fn reopening_deep_inside_a_tall_message_shows_the_place_it_was_closed_at() {
    let mut m = Mounted::ending_at(1, 1025);
    let shown = read_into_the_tall_message(&mut m, 0.75);
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    let reopened = m.position();
    assert!(
        reopened.index == 25 && (reopened.offset.0 - shown.offset.0).abs() <= 1.0,
        "reopened at {reopened:?}, shown {shown:?}"
    );
}

/// Closes Chat at a place and opens it at `width`, as a new list of another host shows it. Gives
/// the place each commit on the way left the list at.
fn reopen_at(m: &mut Mounted, width: f32) -> Vec<ListScrollPosition> {
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    m.core.set_viewport(Size::new(Points(width), Points(240.0)));
    for change in [Change::Open(true), Change::Active(true)] {
        m.changes.try_send(change).expect("mounted change receiver");
    }
    let mut committed = Vec::new();
    for _ in 0..12 {
        m.flush(Frames::Hold);
        committed.push(m.position());
        if !m.core.wants_frame() {
            break;
        }
        m.core.run_frame(nsh_core::time::now());
    }
    m.settle();
    committed
}

/// A place in a tall message shows the same share of it in a list of another width, as Open as
/// window makes one: the depth in points counts from a height the message doesn't have there. A
/// wider list has a shorter message, which that depth runs past; a cell that showed another row
/// reports that row's frame before its own, and no commit shows the message's top meanwhile.
/// Mutations: restore the depth in points; set the share from the first size the row's cell
/// reports; set it a frame after the cell's own size.
#[test]
fn a_place_in_a_tall_message_is_the_same_share_of_it_at_another_width() {
    for (ratio, newest, share, width) in [
        (1.0, 1025, 0.75, 900.0),
        (1.0, 1025, 0.03, 216.0),
        (1.0, 1000, 0.4, 900.0),
        (1.0, 1025, 0.75, 216.0),
        (1.0, 1025, 0.75, 480.0),
        (1.25, 1025, 0.75, 642.0 / 1.25),
        (1.5, 1025, 0.75, 770.0 / 1.5),
    ] {
        let mut m = Mounted::ending_at(1, newest);
        show_at(&mut m, ratio, 480.0 * ratio);
        m.settle();
        let shown = if newest == 1025 {
            read_into_the_tall_message(&mut m, share)
        } else {
            let up = (1.0 - share) * m.tall_row_height();
            m.scroll(m.physical_sample().offset.y.0 - up);
            apply_reader_inputs(&mut m);
            m.position()
        };
        let before = shown.offset.0 / m.tall_row_height();
        assert!(before > 0.02, "fixture at {before}");
        let committed = reopen_at(&mut m, width);
        let now = m.position();
        let after = now.offset.0 / m.tall_row_height();
        assert!(
            now.index == shown.index && (after - before).abs() <= 0.02,
            "{share} of it, ending at {newest}, {width} wide at {ratio}: {now:?}, {after} of it, not {before}"
        );
        let top = committed
            .iter()
            .find(|at| at.index == shown.index && at.offset.0 < 1.0);
        assert_eq!(top, None, "{share} of it, {width} wide: the message's top");
    }
}

/// Chat stays open through small steps and a single jump from 520 to 900 pixels and back.
/// At four screen scales and two viewport heights the first layout shows the same share of the
/// message. At 114 DPI a row is half a pixel wider than the list less its sides at every width.
/// Mutations: scroll by the old depth until the cell reports; set the share a frame late;
/// tell a row's first layout by whether the list holds a size for it, which a new text size
/// clears; take a row's width for the list's column only when the two are equal to the last bit,
/// or under half a pixel apart.
#[test]
fn each_new_size_of_an_open_list_shows_the_same_share_of_a_tall_message_at_once() {
    let share = |m: &Mounted| m.position().offset.0 / m.tall_row_height();
    let no_texts: &[f32] = &[];
    for (ratio, pixels, height, texts) in [
        (
            1.0,
            [520.0, 640.0, 900.0, 700.0, 480.0],
            240.0,
            &[1.5, 2.0][..],
        ),
        (1.0, [520.0, 900.0, 520.0, 900.0, 480.0], 360.0, no_texts),
        (1.25, [642.0, 800.0, 1125.0, 875.0, 600.0], 240.0, no_texts),
        (1.5, [770.0, 960.0, 1350.0, 1050.0, 720.0], 240.0, no_texts),
        (
            1.1875,
            [684.0, 800.0, 1070.0, 830.0, 684.0],
            240.0,
            &[1.5][..],
        ),
    ] {
        let mut m = Mounted::ending_at(1, 1025);
        show_at(&mut m, ratio, 480.0 * ratio);
        m.settle();
        let shown = read_into_the_tall_message(&mut m, 0.75);
        let before = share(&m);
        for pixels in pixels {
            set_text_size(
                &mut m,
                1.0,
                ratio,
                Size::new(px(pixels / ratio), px(height)),
            );
            m.flush(Frames::Hold);
            assert_eq!(
                m.position().index,
                shown.index,
                "{pixels} pixels at {ratio}"
            );
            let (now, after) = (m.position(), share(&m));
            assert!(
                (after - before).abs() <= 0.02,
                "{pixels} pixels wide at {ratio}: {now:?}, {after} of it, not {before}"
            );
        }
        for &text in texts {
            let extent = Size::new(Points(pixels[4] / ratio), Points(height));
            set_text_size(&mut m, text, ratio, extent);
            m.flush(Frames::Hold);
            let (now, after) = (m.position(), share(&m));
            assert!(
                now.index == shown.index && (after - before).abs() <= 0.02,
                "text at {text}: {now:?}, {after} of it, not {before}"
            );
        }
    }
}

/// A reader moves the list in the frame after its row's first layout, with a sample Chat can't
/// read at once: the list stays where they put it. Mutation: restore on that frame whatever moved
/// the list since.
#[test]
fn a_reader_who_scrolls_before_the_share_is_set_keeps_their_place() {
    let mut m = Mounted::ending_at(1, 1025);
    read_into_the_tall_message(&mut m, 0.75);
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    m.core.set_viewport(Size::new(Points(900.0), Points(240.0)));
    for change in [Change::Open(true), Change::Active(true)] {
        m.changes.try_send(change).expect("mounted change receiver");
    }
    let laid_out = (0..12).any(|_| {
        m.flush(Frames::Hold);
        let there = m.position().index == 25 && m.core.wants_frame();
        if !there {
            m.core.run_frame(nsh_core::time::now());
        }
        there
    });
    assert!(laid_out, "the row's first layout asks for a frame");
    let before = m.position();
    m.unmarked_gesture(40.0, Geometry::Unavailable);
    apply_reader_inputs(&mut m);
    let now = m.position();
    assert!(
        now.index == 25 && (now.offset.0 - before.offset.0 - 40.0).abs() <= 1.0,
        "the reader went 40 points on from {before:?}, and the list shows {now:?}"
    );
}

/// The list holds what shows still with a scroll of its own when a row over it is measured, and a
/// sample the system made before it applied that scroll says only which way the reader went.
/// Mutation: read no place after such a sample.
#[test]
fn a_swipe_that_stops_as_the_list_scrolls_by_itself_saves_the_place_it_shows() {
    let mut m = Mounted::new(1);
    let (before, mut late, _) = meet_a_scroll_of_the_lists_own(&mut m);
    // The next frame took the reader 30 points on before that scroll reached the system. They stop.
    late.offset.y -= Points(30.0);
    late.delta.y = Points(-30.0);
    stop_and_reopen(&mut m, before, late);
}

/// The same, where the last sample is a jump into rows no layout has shown: the list places them
/// by its estimate until their cells are bound. Mutation: measure the place of such a sample
/// before the rows it reached are bound.
#[test]
fn a_jump_that_meets_the_lists_own_scroll_saves_the_place_the_list_settles_at() {
    let mut m = Mounted::ending_at(1, 1025);
    let (before, mut late, by) = meet_a_scroll_of_the_lists_own(&mut m);
    let to = Points(unseen_tall_message_offset(30.0)) - by;
    late.delta.y = to - late.offset.y;
    late.offset.y = to;
    let shown = stop_and_reopen(&mut m, before, late);
    assert!(
        shown.index == 25 && shown.offset.0 > 240.0,
        "its measured height moved the place its estimate gave: {shown:?}"
    );
}

/// A sample made before a key's scroll reached the system says which way the reader was going,
/// and the list shows where the key took it. Mutation: follow the end after such a sample.
#[test]
fn a_swipe_sample_that_arrives_after_a_keys_scroll_does_not_follow_the_end() {
    let mut m = Mounted::new(1);
    let list = m.list();
    m.scroll(m.end() - 20.0);
    apply_reader_inputs(&mut m);
    let before = m.applied.get(&list).copied().unwrap_or_default();
    let late = m.unmarked_sample(10.0, Geometry::Available);
    m.key("ArrowDown");
    apply_reader_inputs(&mut m);
    assert!(
        m.button("Latest ↓").is_some(),
        "the key reads, at the end too"
    );
    assert!(m.core.reader_scrolled(list, before, late));
    apply_reader_inputs(&mut m);
    assert!(
        m.button("Latest ↓").is_some(),
        "a sample older than the key's scroll resumed following"
    );
}

/// A queued move, or the last move drained by the command itself, must not undo the jump.
/// Mutations: accept a pre-jump sample; drop every swipe while a scroll is still pending.
#[test]
fn end_and_latest_retire_an_earlier_swipe_but_not_one_during_the_next_line() {
    enum Delivery {
        BeforeCommit,
        Queued,
        Interrupted,
    }
    const LATEST: &str = "Kumo is answering ↓";
    for (button, distance, movement) in [
        (false, 20.0, 10.0),
        (true, 300.0, -10.0),
        (false, 1600.0, -10.0),
    ] {
        for delivery in [
            Delivery::BeforeCommit,
            Delivery::Queued,
            Delivery::Interrupted,
        ] {
            let mut m = Mounted::new(1);
            stream(&mut m, "an answer");
            m.change(Change::Publish);
            let list = m.list();
            m.scroll(m.end() - distance);
            apply_reader_inputs(&mut m);
            if distance > 1000.0 {
                assert!(!m.words().contains(&"an answer"), "the answer is not bound");
            }
            let before = m.applied.get(&list).copied().unwrap_or_default();
            let mut old = m.unmarked_sample(movement, Geometry::Available);
            if button {
                assert!(m.core.component_event(
                    m.button(LATEST).expect("reading above the answer"),
                    EventKind::Press,
                    &EventPayload::Press(PressEvent::default()),
                ));
            } else {
                let mut key = KeyEvent::default();
                key.key = "End".into();
                assert!(
                    m.core
                        .component_event(list, EventKind::KeyDown, &EventPayload::Key(key))
                );
            }
            if !matches!(delivery, Delivery::BeforeCommit) {
                apply_reader_inputs(&mut m);
            }
            if matches!(delivery, Delivery::Interrupted) {
                old = ReaderScrollEvent {
                    offset: old.offset,
                    ..m.unmarked_sample(movement, Geometry::Unavailable)
                };
            }
            m.core.reader_scrolled(list, before, old);
            apply_reader_inputs(&mut m);
            m.change(Change::Publish);
            assert_eq!(m.button(LATEST), None, "the earlier swipe arrived late");
            let end = m.end();
            assert!((m.physical_sample().offset.y.0 - end).abs() <= 1.0);

            let after = m.applied.get(&list).copied().unwrap_or_default();
            let fresh = m.unmarked_sample(-80.0, Geometry::Available);
            stream(&mut m, "\na new line");
            m.change(Change::Publish);
            assert!(m.end() > end && (m.physical_sample().offset.y.0 - m.end()).abs() <= 1.0);
            assert!(m.applied[&list] > after);
            if matches!(delivery, Delivery::Queued) {
                m.unmarked_gesture(-80.0, Geometry::Available);
            } else {
                assert!(m.core.reader_scrolled(list, after, fresh));
            }
            m.flush(Frames::Hold);
            assert!(m.button(LATEST).is_some(), "the new swipe stops following");
            apply_reader_inputs(&mut m);
            assert!((m.end() - m.physical_sample().offset.y.0 - 80.0).abs() <= 1.0);
        }
    }
}

#[test]
fn a_swipe_during_growth_still_leaves_the_end_when_the_stored_row_lands_first() {
    let mut m = stored(&[(PageEventKind::User, &"A line to read.\n".repeat(50))]);
    stream(&mut m, "An answer");
    m.change(Change::Publish);
    m.key("End");
    apply_reader_inputs(&mut m);
    let list = m.list();
    let before = m.applied[&list];
    let fresh = m.unmarked_sample(-80.0, Geometry::Available);
    stream(&mut m, "\na new line");
    m.change(Change::Publish);
    assert!(m.applied[&list] > before);
    assert!(m.core.reader_scrolled(list, before, fresh));
    store_answer(&mut m, RunId(7), 2, "An answer\na new line");
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    assert!(m.button("Latest ↓").is_some(), "the reader left the end");
}

/// Rebuilding the list to retire old input took the focused control away with its cell.
#[test]
fn end_keeps_the_focused_control_in_an_answer_that_stays_in_view() {
    let (mut m, copy) = focused_live_code();
    m.key("End");
    assert_eq!(m.control("Copy code"), Some(copy));
    assert!(m.focused.is_empty(), "{:?}", m.focused);
}

/// Reads up from near the end until a row measured over the view makes the list scroll by itself:
/// the count applied before that scroll, the sample that met it and how far the list moved.
fn meet_a_scroll_of_the_lists_own(m: &mut Mounted) -> (u32, ReaderScrollEvent, Points) {
    let list = m.list();
    m.scroll(m.end() - 300.0);
    apply_reader_inputs(m);
    (0..60)
        .find_map(|_| {
            let before = m.applied.get(&list).copied().unwrap_or_default();
            let sample = m.unmarked_sample(-40.0, Geometry::Available);
            m.native_reader(sample.clone());
            apply_reader_inputs(m);
            let by = m.physical_sample().offset.y - sample.offset.y;
            (m.applied.get(&list).copied().unwrap_or_default() != before)
                .then_some((before, sample, by))
        })
        .expect("a row measured over the view moves the list")
}

/// The system's `late` sample, made before the scroll counted after `before` reached it, is the
/// reader's last: they stop, and the system comes to where the list's own scrolls take it from
/// there. The place the list then shows, which reopening must show again.
fn stop_and_reopen(m: &mut Mounted, before: u32, late: ReaderScrollEvent) -> ListScrollPosition {
    let list = m.list();
    assert!(
        m.core.reader_scrolled(list, before, late),
        "the late sample reaches the mounted list"
    );
    apply_reader_inputs(m);
    let at = point(Points(0.0), m.physical_sample().offset.y);
    let applied = m.applied.get(&list).copied().unwrap_or_default();
    m.core.set_scroll_offset(list, at, applied);
    apply_reader_inputs(m);
    let shown = m.position();
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    let reopened = m.position();
    assert!(
        reopened.index == shown.index && (reopened.offset.0 - shown.offset.0).abs() <= 1.0,
        "reopened at {reopened:?}, shown {shown:?}"
    );
    shown
}

/// Latest stays up while Chat closes and reopens with the reader's place kept, and takes a press
/// in the visit that follows. Mutation: keep the button of the visit Latest began to show in.
#[test]
fn latest_takes_a_press_after_chat_closes_and_reopens() {
    let mut m = Mounted::new(1);
    let end = m.position();
    m.scroll(m.end() - 300.0);
    apply_reader_inputs(&mut m);
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    assert_ne!(m.position(), end, "reopened at the reader's place");
    m.press("Latest ↓");
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    assert_eq!(m.button("Latest ↓"), None);
    assert_eq!(m.position(), end);
}

#[test]
fn latest_returns_to_the_true_end_without_following_a_reader_near_it() {
    let mut m = Mounted::new(4);
    assert_eq!(m.button("Latest ↓"), None);
    m.scroll(0.0);
    m.reading(START);
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(Some(51)), 1..=50, None);
        runs.apply_state(RunId(1), MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run: RunId(1),
                delta: "Offscreen answer".into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (1, 200));
    assert!(!m.words().contains(&"Offscreen answer"));
    let list = m.list();
    let before = m.applied[&list];
    let old = m.unmarked_sample(10.0, Geometry::Available);
    m.press("Kumo is answering ↓");
    m.core.reader_scrolled(list, before, old);
    m.settle();
    let input = m.sent().expect("Latest requests the true end");
    assert!(matches!(input, Input::Latest));
    m.chat.fixture_input(&input);
    assert!(m.quiet(), "one request to return to the newest page");
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 202..=251, Some(202));
        runs.apply_state(RunId(1), MAIN, Phase::Done, None);
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (202, 251));
    assert_eq!(m.button("Latest ↓"), None);
    let end = m.position();
    m.scroll(m.end() - 16.0);
    let at = m.reading(INSIDE);
    assert_ne!(m.position(), end);
    m.assert_at(at);
    m.press("Latest ↓");
    let input = m
        .sent()
        .expect("Latest changes the history owner's reading intent");
    assert!(matches!(input, Input::Latest));
    m.chat.fixture_input(&input);
    m.chat.fixture_update(|threads, _| {
        assert!(
            threads.requests().is_empty(),
            "a loaded end needs no wire page"
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.button("Latest ↓"), None);
    assert_eq!(m.position(), end);
}

#[test]
fn latests_slot_keeps_the_lists_viewport_and_extent_as_reaching_the_end_hides_it() {
    let mut m = Mounted::new(1);
    let height = |m: &Mounted| {
        m.core
            .measure(m.list())
            .expect("mounted list")
            .frame
            .size
            .height
    };
    assert_eq!(m.button("Latest ↓"), None);
    let (viewport, end) = (height(&m), m.end());
    m.scroll(end - 120.0);
    m.reading(INSIDE);
    let latest = m
        .button("Latest ↓")
        .expect("reading above the end offers Latest");
    assert_eq!(height(&m), viewport, "Latest takes no height from the list");
    assert_eq!(m.end(), end, "the scroll extent under the thumb stays put");
    let (list, pill) = (
        m.core.measure(m.list()).expect("mounted list"),
        m.core.measure(latest).expect("mounted Latest"),
    );
    assert!(
        pill.page.y.0 >= list.page.y.0 + viewport.0,
        "Latest at {} covers rows above the list's bottom at {}",
        pill.page.y.0,
        list.page.y.0 + viewport.0
    );

    m.scroll(end);
    m.settle();
    arrived(&mut m);
    assert_eq!(m.button("Latest ↓"), None);
    assert_eq!((height(&m), m.end()), (viewport, end));
    assert_eq!(m.physical_sample().offset.y.0, end, "still at the end");
}

/// Kumo's live answer in `m` grows by `delta`, shown at the next publish.
fn stream(m: &mut Mounted, delta: &str) {
    m.chat.fixture_update(|threads, runs| {
        let run = runs.stoppable().unwrap_or(RunId(7));
        runs.apply_state(
            run,
            threads.open.expect("open chat"),
            Phase::Answering,
            None,
        );
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: delta.into(),
            },
            1,
        );
    });
}

/// The one input a reader's arrival at the end sends, applied.
fn arrived(m: &mut Mounted) {
    let Ok(input @ Input::Scrolled(_, Reading::Following, END)) = m.sent() else {
        panic!("arriving at the end follows it");
    };
    assert!(m.quiet(), "one arrival");
    m.chat.fixture_input(&input);
}

pub(crate) fn assert_send_follows(chat: Chat, send: impl FnOnce()) {
    let mut m = Mounted::from_chat::<false>(chat);
    let end = m.position();
    m.scroll(m.end() - 100.0);
    m.reading(INSIDE);
    assert_ne!(m.position(), end, "the reader left the end");
    assert!(m.button("Latest ↓").is_some(), "reading back offers Latest");
    let list = m.list();
    let applied = m.applied.get(&list).copied().unwrap_or_default();
    let delayed = m.sample_to(m.end() - 120.0);
    let partial = m.unmarked_sample(20.0, Geometry::Unavailable);
    m.chat.take_change();
    send();
    assert!(m.chat.take_change(), "the send wakes Chat");
    m.change(Change::Publish);
    assert_eq!(m.button("Latest ↓"), None, "the send resumes following");
    assert!(
        (m.physical_sample().offset.y.0 - m.end()).abs() <= 1.0,
        "the send reaches the end"
    );
    m.core.reader_scrolled(list, applied, delayed);
    m.core.reader_scrolled(list, applied, partial);
    m.settle();
    assert_eq!(m.button("Latest ↓"), None, "a pre-send move arrived late");
    assert!(
        (m.physical_sample().offset.y.0 - m.end()).abs() <= 1.0,
        "a late move cannot displace the reader"
    );
    let before = m.end();
    stream(&mut m, "One line\nand another\nand one more\nand a fourth");
    m.change(Change::Publish);
    assert!(m.end() > before, "the answer grew");
    assert!(
        (m.physical_sample().offset.y.0 - m.end()).abs() <= 1.0,
        "the next arrival stays in view"
    );
}

struct ThumbHost {
    clock: Cell<f64>,
    state: RefCell<ScrollState>,
    viewport: Size<Points>,
    reader: Cell<Option<Points>>,
}

impl ScrollHost for ThumbHost {
    fn scroll<R>(&self, f: impl FnOnce(&ScrollState, Size<Points>) -> R) -> Option<R> {
        Some(f(&self.state.borrow(), self.viewport))
    }

    fn scroll_mut<R>(&self, f: impl FnOnce(&mut ScrollState, Size<Points>) -> R) -> Option<R> {
        Some(f(&mut self.state.borrow_mut(), self.viewport))
    }

    fn now(&self) -> f64 {
        self.clock.get()
    }

    fn listens(&self, _: EventKind) -> bool {
        false
    }

    fn event(&self, _: EventKind, _: EventPayload) {}
    fn report(&self, _: Point<Points>, _: u32) {}
    fn moved(&self, _: Point<Points>) {}
    fn reader_moved(&self, offset: Point<Points>, _: Point<Points>) {
        self.reader.set(Some(offset.y));
    }
    fn pulled(&self, _: Points) {}
    fn relayout(&self) {}
    fn redraw(&self) {}

    fn attached(&self) -> bool {
        false
    }

    fn start_ticking(&self) {}
}

fn scroll_host(sample: &ReaderScrollEvent) -> ThumbHost {
    let mut state = ScrollState::default();
    state.content = sample.content_size;
    state.y = sample.offset.y;
    state.indicator = true;
    ThumbHost {
        clock: Cell::default(),
        state: RefCell::new(state),
        viewport: sample.size,
        reader: Cell::new(None),
    }
}

#[test]
fn revealing_keyboard_focus_above_the_viewport_pauses_following() {
    let mut m = Mounted::new(1);
    let host = scroll_host(&m.physical_sample());
    host.state
        .borrow_mut()
        .behavior
        .clone_from(&m.scroll_behavior[&m.list()]);
    assert_eq!(scroll::reveal(&host, px(32.0), px(20.0)), px(0.0));
    assert_eq!(host.reader.take(), None);
    let moved = scroll::reveal(&host, px(-150.0), px(20.0));
    assert!(moved.0 <= -150.0);
    scroll::frame(&host, 1000.0);
    let y = host.state.borrow().y;
    let sample = m.sample_to(y.0);
    assert_eq!(sample.delta.y, moved);
    assert_eq!(host.reader.take(), Some(y));
    m.native_reader(sample);
    m.settle();
    assert!(m.button("Latest ↓").is_some());
    let at = m.reading(INSIDE);
    stream(&mut m, "Background answer");
    m.change(Change::Publish);
    assert!(m.button("Kumo is answering ↓").is_some());
    m.core.set_viewport(Size::new(px(280.0), px(240.0)));
    m.settle();
    m.assert_at(at);
}

fn hold_thumb_at_end(m: &mut Mounted) -> ThumbHost {
    m.scroll(m.end() - 120.0);
    m.reading(INSIDE);
    let thumb = scroll_host(&m.physical_sample());
    scroll::thumb_begin(&thumb);
    scroll::thumb_move(&thumb, point(px(0.0), px(20.0)));
    let end = thumb.state.borrow().y.0;
    assert!((end - m.end()).abs() <= 1.0, "the thumb reached the end");
    m.scroll(end);
    m.settle();
    arrived(m);
    thumb
}

fn publish_during_thumb_drag(m: &mut Mounted, thumb: &ThumbHost) {
    let list = m.list();
    m.changes
        .try_send(Change::Publish)
        .expect("mounted change receiver");
    m.flush_with_mounts(Frames::Advance, |item| match item {
        MountItem::ScrollContent { id, size } if *id == list => scroll::content(thumb, *size),
        MountItem::ScrollBy { id, dx, dy } if *id == list => {
            scroll::scroll_by(thumb, point(*dx, *dy));
        }
        MountItem::Command { id, command } if *id == list => scroll::command(thumb, command),
        _ => {}
    });
    assert_eq!(m.list(), list, "the thumb's viewport stays mounted");
    let end = thumb.state.borrow().y.0;
    assert!(
        (end - m.end()).abs() <= 1.0,
        "the list still follows the end: thumb at {end}, core at {}, end {}",
        m.physical_sample().offset.y.0,
        m.end()
    );
}

fn finish_thumb_drag(m: &mut Mounted, thumb: &ThumbHost) {
    let end = thumb.state.borrow().y.0;
    scroll::thumb_move(thumb, point(px(0.0), px(-20.0)));
    let up = thumb.state.borrow().y.0;
    assert!(up < end - 1.0, "the held thumb moves up: {end} -> {up}");
    m.scroll(up);
    m.reading(INSIDE);
    scroll::thumb_end(thumb);
}

#[test]
fn a_held_chat_thumb_survives_a_row_arriving() {
    let mut m = Mounted::new(1);
    let thumb = hold_thumb_at_end(&mut m);
    let old_end = m.end();
    stream(&mut m, "A new answer arrived.");
    publish_during_thumb_drag(&mut m, &thumb);
    assert!(m.end() > old_end, "the arriving row grew the list");
    finish_thumb_drag(&mut m, &thumb);
}

#[test]
fn a_held_chat_thumb_follows_a_new_row_as_the_full_window_rotates() {
    let mut m = Mounted::ending_at(4, 1199);
    assert_eq!(m.window(), (1000, 1199));
    m.move_to(0.0);
    m.settle();
    assert!(m.tall_row_height() > 82.0);
    let thumb = hold_thumb_at_end(&mut m);
    let old_end = m.end();
    m.chat.fixture_update(|threads, _| {
        threads.run_state(MAIN);
        reply(threads, &older(None), 1151..=1200, Some(1151));
    });
    publish_during_thumb_drag(&mut m, &thumb);
    assert_eq!(m.window(), (1001, 1200));
    assert!(
        m.end() < old_end - 82.0,
        "evicting the tall row shrinks the end"
    );
    assert_eq!(m.button("Latest ↓"), None);
    let newest = m
        .props
        .iter()
        .find_map(|(&id, p)| {
            (p.accessibility.label.as_deref()
                == Some("You: Row 1200 with text that wraps at a narrow width."))
            .then_some(id)
        })
        .expect("newest message is mounted");
    let newest = m.core.measure(newest).expect("newest message bounds");
    let list = m.core.measure(m.list()).expect("list viewport");
    assert!(newest.page.y + newest.frame.size.height <= list.page.y + list.frame.size.height);
    finish_thumb_drag(&mut m, &thumb);
}

#[test]
fn a_held_chat_thumb_survives_the_live_answer_becoming_stored() {
    let mut m = Mounted::new(1);
    stream(&mut m, "Live words.");
    m.change(Change::Publish);
    let thumb = hold_thumb_at_end(&mut m);
    let run = RunId(7);
    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        let mut events = vec![PageEvent {
            id: EventId(251),
            created_ms: 0,
            run: Some(run),
            kind: PageEventKind::AssistantText,
            text: "Stored words.".into(),
            cut: false,
            written: false,
        }];
        events.extend(threads.events.iter().take(49).cloned());
        let next = events.last().map(|e| e.id);
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events,
                next,
            },
            1,
        );
    });
    publish_during_thumb_drag(&mut m, &thumb);
    assert_eq!(m.window().1, 251, "storage owns the final answer");
    finish_thumb_drag(&mut m, &thumb);
}

#[test]
fn a_reader_arriving_at_the_end_follows_the_answer_streaming_there() {
    const LATEST: &str = "Kumo is answering ↓";
    let mut m = Mounted::new(1);
    stream(&mut m, "a new answer");
    m.change(Change::Publish);
    let end = m.end();
    m.scroll(end - 120.0);
    m.reading(INSIDE);
    // The last 2 pt are within a platform's rounding of where the list was.
    m.scroll(end - 2.0);
    m.reading(INSIDE);
    m.scroll(end);
    m.settle();
    arrived(&mut m);
    assert_eq!(m.button(LATEST), None);
    stream(&mut m, "\nanother line\na third line\none more line");
    m.change(Change::Publish);
    assert!(m.end() > end + 20.0, "the answer moved the end");
    let (at, end) = (m.physical_sample().offset.y.0, m.end());
    assert!(
        (at - end).abs() <= 1.0,
        "a two-step arrival follows the answer: at {at}, end {end}"
    );

    m.scroll(m.end() - 120.0);
    m.reading(INSIDE);
    assert!(m.button(LATEST).is_some(), "leaving the end still detaches");

    // The arrival and the next line land in the same turn.
    let end = m.end();
    let sample = m.sample_to(end);
    stream(&mut m, "\nand a line that lands with the arrival");
    m.changes
        .try_send(Change::Publish)
        .expect("mounted change receiver");
    m.native_reader(sample);
    m.settle();
    arrived(&mut m);
    assert!(m.end() > end + 10.0, "the line moved the end");
    let (at, end) = (m.physical_sample().offset.y.0, m.end());
    assert!(
        (at - end).abs() <= 1.0,
        "growth committed with the arrival is followed: at {at}, end {end}"
    );
    assert_eq!(m.button(LATEST), None);
}

#[test]
fn a_failed_history_read_offers_retry_until_the_page_is_read_or_history_goes_offline() {
    let mut m = Mounted::new(0);
    assert_eq!(m.words(), ["Loading messages…"]);
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(DataToShell::PageFailed { request }, 1);
    });
    m.change(Change::Publish);
    assert_eq!(m.words(), ["Couldn't load messages.", "Try again"]);
    m.press("Try again");
    let retry = m.sent().expect("Try again retries history");
    assert!(matches!(retry, Input::Retry));
    assert!(m.quiet());
    m.chat.fixture_input(&retry);
    m.change(Change::Publish);
    assert_eq!(m.words(), ["Loading messages…"]);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(None), 7..=7, None));
    m.change(Change::Publish);
    assert!(
        m.words()
            .contains(&"Row 7 with text that wraps at a narrow width.")
    );
    assert_eq!(m.button("Try again"), None);
    m.chat.fixture_update(|threads, _| threads.disconnected());
    m.change(Change::Publish);
    assert_eq!(m.words(), ["Conversation history is unavailable."]);
    assert_eq!(m.button("Try again"), None);
}

#[test]
fn an_empty_history_greets_and_names_the_talk_keys_under_the_greeting() {
    let mut m = Mounted::new(0);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(None), RangeInclusive::new(1, 0), None));
    m.change(Change::Publish);
    assert_eq!(
        m.words(),
        ["Hi, I’m Kumo", "Type below, or hold Ctrl + Alt to speak"]
    );
}

#[test]
fn resizing_inside_a_tall_message_keeps_the_same_share_of_its_height() {
    let mut m = Mounted::ending_at(1, 1000);
    let wide_height = m.tall_row_height();
    let start = m.end() - m.position().offset.0;
    m.scroll(start + wide_height * 0.4);
    let at = m.reading(INSIDE);
    assert_eq!(at.event, EventId(1000));
    let fraction = at.offset / wide_height;
    assert!((fraction - 0.4).abs() < 0.01, "fixture at {fraction}");
    m.core.set_viewport(Size::new(Points(216.0), Points(240.0)));
    m.settle();
    let narrow_height = m.tall_row_height();
    assert!(narrow_height > 1.5 * wide_height, "the message must rewrap");
    let p = m.position();
    assert_eq!(p.index, 50, "still in the last message");
    let expected = fraction * narrow_height;
    assert!(
        (p.offset.0 - expected).abs() <= 1.0,
        "restored {} pt, expected {expected} pt",
        p.offset.0
    );
}

/// A message taller than the list, and one shorter, each read partway and with the text then grown
/// and shrunk back: the same share of it is over the list's top.
#[test]
fn a_text_size_change_keeps_the_message_being_read_in_view() {
    let extent = Size::new(Points(480.0), Points(240.0));
    for (said, tall) in [("You: A tall message", true), ("You: Row 999 with", false)] {
        let mut m = Mounted::ending_at(1, 1000);
        resize_text(&mut m, 2.25, extent);
        let start = m.end() - m.position().offset.0;
        m.scroll(if tall {
            start + 0.6 * m.tall_row_height()
        } else {
            start - 40.0
        });
        let at = m.reading(INSIDE);
        assert_eq!(at.event == EventId(1000), tall);
        let share = |m: &Mounted| {
            let p = m.position();
            (p.index, p.offset.0 / m.row_height(said))
        };
        let (index, before) = share(&m);
        assert!(before > 0.1, "fixture at {before}");
        for (text, width) in [(1.0, 480.0), (2.25, 480.0), (1.0, 300.0), (1.5, 400.0)] {
            resize_text(&mut m, text, Size::new(Points(width), Points(240.0)));
            let (now, after) = share(&m);
            assert_eq!(now, index, "text x{text}, {width} wide: another message");
            assert!(
                (after - before).abs() <= 0.02,
                "text x{text}, {width} wide: {after} of it is past, not {before}"
            );
        }
    }
}

/// Mounts Chat in the panel, or in a window, with these stored messages, oldest first.
fn chat_with(host: HostKind, messages: &[(PageEventKind, &str)], extent: Size<Points>) -> Mounted {
    let window = matches!(host, HostKind::Window);
    let mut m = if window {
        Mounted::mount::<true>(0, 250)
    } else {
        Mounted::new(0)
    };
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        let mut events: Vec<_> = (1..).zip(messages).collect();
        events.reverse();
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: events
                    .into_iter()
                    .map(|(id, (kind, text))| PageEvent {
                        id: EventId(id),
                        created_ms: 0,
                        run: None,
                        kind: kind.clone(),
                        text: (*text).into(),
                        cut: false,
                        written: false,
                    })
                    .collect(),
                next: None,
            },
            1,
        );
    });
    if window {
        m.change(Change::UseSecond);
    }
    resize_text(&mut m, 1.0, extent);
    m.change(Change::Publish);
    m
}

/// The panel's answers stop at 640 points at 100% text, live or stored, while a table, the person's
/// words and a window's answers go on as wide as they did. Mutations: cap the window too; cap the
/// person's words or a table; leave the cap at 640 when the text grows.
#[test]
fn an_answers_lines_stop_widening_only_in_the_docked_panel() {
    let long = |opening: &str| format!("{opening} {}", "words that run on ".repeat(40));
    let answer = format!(
        "{}\n\n# {}\n\n- {}\n\n```\n{}\n```\n\n| Hour | Sky |\n|---|---:|\n| 7 am | {} |",
        long("Plain"),
        long("Heading"),
        long("Listed"),
        long("Coded"),
        long("clear"),
    );
    let mine = long("Mine");
    let messages = [
        (PageEventKind::User, mine.as_str()),
        (PageEventKind::AssistantText, answer.as_str()),
    ];
    for (panel, text, docked, window) in [
        (520.0, 1.0, 408.0, 408.0),
        (720.0, 1.0, 578.0, 578.0),
        (864.0, 1.0, 640.0, 700.4),
        (900.0, 1.0, 640.0, 731.0),
        (1280.0, 1.5, 960.0, 1054.0),
        (1280.0, 2.25, 1054.0, 1054.0),
    ] {
        let column = panel - 40.0;
        let extent = Size::new(Points(panel), Points(6000.0));
        let [in_panel, in_window] = [HostKind::Panel, HostKind::Window].map(|host| {
            let mut m = chat_with(host, &messages, extent);
            resize_text(&mut m, text, extent);
            m.chat.fixture_update(|_, runs| {
                runs.apply_state(RunId(1), MAIN, Phase::Answering, None);
                runs.apply_data(
                    DataToShell::AssistantText {
                        run: RunId(1),
                        delta: long("Live").into(),
                    },
                    1,
                );
            });
            m.change(Change::Publish);
            [
                "Plain", "Heading", "Listed", "Live", "Coded", "clear", "Mine",
            ]
            .map(|opening| m.across(opening))
        });
        let case = format!("{panel} wide, text x{text}: {in_panel:?}, {in_window:?}");
        for (at, prose) in [(in_panel, docked), (in_window, window)] {
            let [plain, heading, listed, live, code, clear, _] = at;
            for line in [plain, heading, live] {
                assert!((line[1] - line[0] - prose).abs() < 0.6, "{case}");
            }
            assert!(listed[1] - listed[0] <= prose + 0.6, "{case}");
            assert!((clear[1] - (20.0 + column)).abs() < 0.6, "{case}");
            assert!(code[1] - code[0] > column - 30.0, "{case}");
        }
        assert_eq!(in_panel[6], in_window[6], "the person's words, {case}");
    }
}

/// An answer's passage stays at the list's top as the panel goes from Small to each wider choice and
/// back, past where its lines stop widening.
#[test]
fn a_new_panel_width_keeps_the_answer_being_read_in_view() {
    let answer = "An answer read passage by passage. ".repeat(200);
    let extent = |width| Size::new(Points(width), Points(480.0));
    let messages = [
        (PageEventKind::User, "Tell me."),
        (PageEventKind::AssistantText, answer.as_str()),
    ];
    let mut m = chat_with(HostKind::Panel, &messages, extent(520.0));
    let height = m.row_height("Kumo: An answer");
    let start = m.end() - m.position().offset.0;
    m.scroll(start + 0.4 * height);
    m.reading(INSIDE);
    let share = |m: &Mounted| m.position().offset.0 / m.row_height("Kumo: An answer");
    let before = share(&m);
    for width in [720.0, 900.0, 720.0, 900.0, 520.0] {
        m.core.set_viewport(extent(width));
        m.settle();
        let after = share(&m);
        assert!(
            (after - before).abs() <= 0.02,
            "{width} wide: {after} of it is past, not {before}"
        );
    }
}

/// A window measures an answer and is left far from it. In the narrower panel a link's card lands
/// under that answer and the reader goes into it. Back in the window, whose list has no cell on
/// the answer by then, the place is counted from the height the answer has there now, not the
/// one that list kept. Mutation: count a place from a size the list holds from an earlier visit.
#[test]
fn a_height_a_parked_list_kept_for_a_message_places_nothing_in_it() {
    use kumochi_protocol::preview::PreviewText;
    use kumochi_shell_core::threads::chat::RowKey;

    use crate::platform::shell::chat::PreviewShown;

    const LINK: &str = "https://start.example/guide";
    let answer = format!(
        "Read [the guide]({LINK}) today. {}",
        "An answer read passage by passage. ".repeat(60)
    );
    let mut messages = vec![(PageEventKind::AssistantText, answer.as_str())];
    messages.extend((0..40).map(|_| (PageEventKind::User, "A short one.")));
    let extent = |width| Size::new(Points(width), Points(240.0));
    let mut m = chat_with(HostKind::Window, &messages, extent(900.0));
    let go = |m: &mut Mounted, y: f32| {
        m.scroll(y);
        apply_reader_inputs(m);
        apply_reader_inputs(m);
    };
    go(&mut m, 0.0);
    let kept = m.row_height("Kumo: Read");
    let end = m.end();
    go(&mut m, end);
    let switch = |m: &mut Mounted, to: Change, width: f32| {
        m.changes.try_send(to).expect("mounted change receiver");
        m.core.set_viewport(extent(width));
        m.settle();
    };
    switch(&mut m, Change::UseFirst, 480.0);
    let preview = PreviewShown::Loaded(PreviewText {
        title: Some("The guide".into()),
        description: None,
        host: Some("final.example".into()),
    });
    m.chat
        .fixture_preview(RowKey::Event(EventId(1)), LINK, preview);
    m.change(Change::Publish);
    go(&mut m, 0.0);
    let deep = 0.4 * m.row_height("Kumo: Read");
    go(&mut m, deep);
    let deeper = m.physical_sample().offset.y.0 + deep - m.position().offset.0;
    go(&mut m, deeper);
    let share = |m: &Mounted| m.position().offset.0 / m.row_height("Kumo: Read");
    let (shown, before) = (m.position(), share(&m));
    assert!((before - 0.4).abs() < 0.01, "fixture: {shown:?}");
    switch(&mut m, Change::UseSecond, 900.0);
    let (now, after) = (m.position(), share(&m));
    let grown = m.row_height("Kumo: Read") - kept;
    assert!(grown > 30.0, "fixture: the card added {grown}");
    assert!(
        now.index == shown.index && (after - before).abs() <= 0.02,
        "{now:?}, {after} of it, not {before}"
    );
}

/// A message shorter than the list, read partway while a panel takes a new text size and the width
/// that goes with it in two layouts, whichever is first: the same share of it is over the list's
/// top after both. Large text wraps it in the narrow panel.
/// Mutation: follow only a new text size, not the width after it.
#[test]
fn a_short_message_keeps_its_place_when_its_width_and_text_size_change_in_turn() {
    let (small, large) = ((1.0, 480.0), (2.25, 1080.0));
    for (from, to) in [(small, large), (large, small)] {
        for between in [(to.0, from.1), (from.0, to.1)] {
            let mut m = reading_a_short_message(from);
            let (index, before) = short_message_past(&m);
            for (text, width) in [between, to] {
                resize_text(&mut m, text, Size::new(Points(width), Points(240.0)));
                let (now, _) = short_message_past(&m);
                assert_eq!(now, index, "{from:?} by {between:?}: another message");
            }
            let (_, after) = short_message_past(&m);
            assert!(
                (after - before).abs() <= 0.03,
                "{from:?} by {between:?}: {after} of it is past, not {before}"
            );
        }
    }
}

/// A message shorter than the list, read near its end, takes fewer lines at a new width and would
/// end over the list's top at the depth it was read at.
/// Mutation: keep every short message's depth at a new width.
#[test]
fn a_short_message_that_unwraps_at_a_new_width_stays_in_view() {
    let mut m = reading_a_short_message((2.25, 480.0));
    let (index, before) = short_message_past(&m);
    let depth = m.position().offset.0;
    for width in [1080.0, 480.0] {
        m.core.set_viewport(Size::new(Points(width), Points(240.0)));
        m.settle();
        let unwrapped = m.row_height(SHORT_ROW) < depth;
        assert_eq!(unwrapped, width > 480.0, "fixture at {width}");
        let (now, after) = short_message_past(&m);
        assert_eq!(now, index, "{width} wide: another message");
        assert!(
            (after - before).abs() <= 0.03,
            "{width} wide: {after} of it is past, not {before}"
        );
    }
}

const SHORT_ROW: &str = "You: Row 999 with";

#[test]
fn a_wider_parked_window_reopens_inside_the_short_message_the_panel_showed() {
    let extent = |width| Size::new(px(width), px(240.0));
    for share in [0.8, 0.4] {
        let mut m = Mounted::mount::<true>(1, 1000);
        m.change(Change::UseSecond);
        resize_text(&mut m, 2.25, extent(900.0));
        read_short_message(&mut m, 2.25, share);
        let wide = m.row_height(SHORT_ROW);
        m.scroll(m.end());
        apply_reader_inputs(&mut m);
        m.change(Change::UseFirst);
        resize_text(&mut m, 2.25, extent(480.0));
        read_short_message(&mut m, 2.25, share);
        let shown = m.position();
        assert_eq!(
            shown.offset.0 > wide,
            share > 0.5,
            "only the deeper place unwraps past the top"
        );
        m.changes
            .try_send(Change::UseSecond)
            .expect("mounted change receiver");
        m.core.set_viewport(extent(900.0));
        m.flush(Frames::Hold);
        m.core.run_frame(nsh_core::time::now());
        m.flush(Frames::Hold);
        assert_eq!(m.position().index, shown.index, "first restored frame");
        m.settle();
        let depth = if shown.offset.0 > wide {
            share * wide
        } else {
            shown.offset.0
        };
        let now = m.position();
        assert!(
            now.index == shown.index && (now.offset.0 - depth).abs() <= 1.0,
            "at {share} of the panel row, expected {depth} points in the window, saw {now:?}"
        );
    }
}

/// A list at a text size and width, read to four fifths of the message before its last.
fn reading_a_short_message((text, width): (f32, f32)) -> Mounted {
    let mut m = Mounted::ending_at(1, 1000);
    resize_text(&mut m, text, Size::new(Points(width), Points(240.0)));
    read_short_message(&mut m, text, 0.8);
    m
}

fn read_short_message(m: &mut Mounted, text: f32, share: f32) {
    m.scroll(m.end() - m.position().offset.0 - 12.0 * text);
    m.reading(INSIDE);
    let on = share * m.row_height(SHORT_ROW) - m.position().offset.0;
    m.scroll(m.physical_sample().offset.y.0 + on);
    assert_eq!(m.reading(INSIDE).event, EventId(999), "the short message");
    let (_, past) = short_message_past(m);
    assert!((past - share).abs() <= 0.01, "fixture at {past}");
}

/// The row at the list's top, and the share of the short message over it.
fn short_message_past(m: &Mounted) -> (u32, f32) {
    let p = m.position();
    (p.index, p.offset.0 / m.row_height(SHORT_ROW))
}

fn resize_text(m: &mut Mounted, font_scale: f32, extent: Size<Points>) {
    set_text_size(m, font_scale, 1.0, extent);
    m.settle();
}

fn set_text_size(m: &mut Mounted, font_scale: f32, ratio: f32, extent: Size<Points>) {
    m.core.set_viewport(extent);
    m.core.set_font_scale(font_scale);
    m.core.set_environment(Environment {
        os: Os::Windows,
        window: extent,
        font_scale,
        pixel_ratio: ratio,
        ..Environment::default()
    });
}

/// Shows the fixture `pixels` wide on a screen of `ratio` device pixels to a point. A list
/// between 512 and 552 points wide is where its width less its sides and a row's own width,
/// which is whole pixels, come out a rounding apart: 642 pixels at 125%, 770 at 150%. At 114 DPI
/// (1.1875) they are half a pixel apart at every width.
fn show_at(m: &mut Mounted, ratio: f32, pixels: f32) {
    let extent = Size::new(Points(pixels / ratio), Points(240.0));
    m.core.set_viewport(extent);
    m.core.set_environment(Environment {
        os: Os::Windows,
        window: extent,
        pixel_ratio: ratio,
        ..Environment::default()
    });
}

#[test]
fn the_lists_single_tab_stop_moves_the_selected_message_with_arrows() {
    let mut m = Mounted::new(1);
    assert_eq!(
        m.chat.read(|threads, _, _| threads.before),
        Some(EventId(201))
    );
    assert!(m.position().index > 1, "Older is above the viewport");
    assert_eq!(
        m.focus_stops(),
        [m.list()],
        "offscreen Older is not a Tab stop"
    );
    let captures = |key| {
        m.core.key_captured(
            m.list(),
            Some(&Keystroke::parse(key, Os::Windows).expect("valid key")),
        )
    };
    for key in ["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"] {
        assert!(
            captures(key),
            "the cursor owns {key}, not the native scroll default"
        );
    }
    assert!(!captures("Tab"), "Tab leaves the conversation");
    for (key, event) in [("ArrowUp", 250), ("ArrowUp", 249), ("ArrowDown", 250)] {
        m.key(key);
        assert_eq!(
            m.selected_message(),
            format!("You: Row {event} with text that wraps at a narrow width.")
        );
    }
    m.key("Home");
    assert_eq!(m.position().index, 0);
    let older_button = m
        .button("Older messages")
        .expect("Older at the start of the list");
    assert!(
        m.focus_stops().contains(&older_button),
        "Older enters the focus order at the leading edge"
    );
}

/// The list's box fades rows out over its top padding, transparent at its top edge and opaque from
/// where the first row rests, so a row scrolled under the top fades instead of being cut. Chat and
/// the Tasks detail mount this one list. Mutations: drop the mask; end the fade at 0 or 40 pt.
#[test]
fn rows_fade_out_over_the_lists_top_padding() {
    let mut m = Mounted::new(1);
    m.key("Home");
    let list = m.list();
    let masked: Vec<NodeId> = m
        .masks
        .iter()
        .filter(|(_, masks)| !masks.is_empty())
        .map(|(&id, _)| id)
        .collect();
    assert_eq!(masked, [m.parents[&list]], "the list's box alone is masked");
    assert_eq!(
        m.masks[&masked[0]],
        [Gradient {
            kind: GradientKind::Linear { angle: deg(180.0) },
            stops: vec![
                (transparent_black(), px(0.0)).into(),
                (black(), px(20.0)).into()
            ],
            repeating: false,
        }]
    );
    let top = m.core.measure(masked[0]).expect("mounted box").page.y.0;
    let first = m
        .parents
        .iter()
        .filter(|&(_, &parent)| parent == list)
        .filter_map(|(&cell, _)| m.core.measure(cell))
        .map(|cell| cell.page.y.0)
        .min_by(f32::total_cmp)
        .expect("a mounted row");
    assert_eq!(
        first - top,
        20.0,
        "the first row rests where the fade turns opaque"
    );
}

#[test]
fn page_keys_move_the_list_by_its_own_viewport_inside_a_tall_message() {
    let mut m = Mounted::ending_at(1, 1000);
    let at = m.position();
    assert_eq!(at.index, 50);
    let viewport = m.core.measure(m.list()).expect("mounted list").frame.size;
    m.key("PageUp");
    let up = m.position();
    assert_eq!(up.index, at.index);
    assert!(
        (at.offset.0 - up.offset.0 - viewport.height.0).abs() <= 1.0,
        "one viewport up"
    );
    let viewport = m
        .core
        .measure(m.list())
        .expect("reading viewport")
        .frame
        .size;
    m.key("PageDown");
    let down = m.position();
    assert_eq!(down.index, at.index);
    assert!(
        (down.offset.0 - up.offset.0 - viewport.height.0).abs() <= 1.0,
        "one current viewport down"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one gesture from the live answer to its stored row"
)]
fn an_unmarked_native_gesture_remeasures_before_the_scroll_report_and_keeps_its_place_on_close() {
    let mut m = Mounted::new(0);
    let run = RunId(7);
    let first = "An early passage in the live answer. ".repeat(100);
    let growth = "A passage written while the host is closed. ".repeat(100);
    let read_storage = |threads: &mut Threads| {
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(1000),
                    created_ms: 0,
                    run: Some(run),
                    kind: PageEventKind::AssistantText,
                    text: format!("{first}{growth}Stored ending."),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    };
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 951..=999, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: first.as_str().into(),
            },
            1,
        );
        // An early storage read cannot replace a preview until a post-settlement read proves it.
        read_storage(threads);
    });
    m.change(Change::Publish);
    let bottom = m.position();
    let old_row = m.first_row().1.height.0;
    assert_eq!(bottom.index, 50, "following the tall live answer");
    assert!(bottom.offset.0 > 240.0);
    assert!(
        !m.words()
            .iter()
            .any(|text| text.ends_with("Stored ending."))
    );
    m.unmarked_gesture(-48.0, Geometry::Unavailable);
    m.accept_stale_pause();
    m.changes
        .try_send(Change::Open(false))
        .expect("close on the first gesture from Following");
    m.settle();
    m.chat.fixture_update(|_, runs| {
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: growth.as_str().into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        read_storage(threads);
    });
    m.change(Change::Publish);
    m.change(Change::Open(true));
    let detached = m.position();
    assert_eq!(
        detached.index, bottom.index,
        "first unresolved movement must reopen near the previous bottom"
    );
    let reopened_row = m.first_row().1.height.0;
    assert!(
        reopened_row - old_row > 240.0,
        "the stored row grew by more than a viewport"
    );
    assert!(
        m.words()
            .iter()
            .any(|text| text.ends_with("Stored ending.")),
        "mounted the stored event, not the retired live projection"
    );
    assert!(
        (detached.offset.0 - (bottom.offset.0 - 48.0)).abs() <= 1.0,
        "restored {}, expected the pre-growth passage at {}",
        detached.offset.0,
        bottom.offset.0 - 48.0
    );
    assert!(
        m.button("Latest ↓").is_some(),
        "recovery did not resume following"
    );
    while let Ok(input) = m.sent() {
        assert!(!matches!(input, Input::Scrolled(_, Reading::Following, _)));
        m.chat.fixture_input(&input);
    }
    check_unmarked_gestures_in_stored_answer(&mut m);
}

fn check_unmarked_gestures_in_stored_answer(m: &mut Mounted) {
    m.scroll(m.end() - 320.0);
    let initial = m.reading(INSIDE);
    assert_eq!(
        initial.event,
        EventId(1000),
        "the tall answer is now in history"
    );
    assert!(
        initial.offset > 160.0,
        "both gestures fit inside the answer"
    );

    m.unmarked_gesture(-64.0, Geometry::Available);
    let verified = m.reading(INSIDE);
    assert_eq!(
        verified.event, initial.event,
        "same message after the first gesture"
    );
    assert!(
        (verified.offset - (initial.offset - 64.0)).abs() <= 1.0,
        "the deferred measurement sees the input offset, not the previous coalesced offset"
    );

    m.unmarked_gesture(-48.0, Geometry::Unavailable);
    m.changes
        .try_send(Change::Open(false))
        .expect("close before the deferred geometry receipt");
    m.settle();
    m.change(Change::Open(true));
    let reopened = m.position();
    assert_eq!(
        reopened.index, 50,
        "the reopened host is still in the originating message"
    );
    let last_verified = (reopened.offset.0 - verified.offset).abs();
    let exact_gesture = (reopened.offset.0 - (verified.offset - 48.0)).abs();
    assert!(
        last_verified.min(exact_gesture) <= 1.0,
        "reopen must use the verified or originating position, not its own default: {}",
        reopened.offset.0
    );
}

#[test]
fn two_unmeasured_gestures_across_a_row_boundary_cannot_advance_the_verified_fallback() {
    let mut m = Mounted::new(1);
    m.scroll(543.0);
    let verified = m.reading(INSIDE);
    m.assert_at(verified);
    let position = m.position();
    let mut first = m.physical_sample();
    let (inset, row, _) = m.first_row();
    let cross = row.height - inset + Points(12.0);
    let small = Points(if inset.0 >= 8.0 { -4.0 } else { 4.0 });
    assert!(inset + small >= Points(0.0) && inset + small < row.height);
    first.geometry_available = false;
    first.size = Size::default();
    first.content_size = Size::default();
    first.offset.y += cross;
    first.delta.y = cross;
    let mut second = first.clone();
    second.offset.y += small;
    second.delta.y = small;
    let list = m.list();
    let applied = m.applied.get(&list).copied().unwrap_or_default();
    assert!(m.core.reader_scrolled(list, applied, first));
    assert!(m.core.reader_scrolled(list, applied, second));
    m.changes
        .try_send(Change::Open(false))
        .expect("close before either geometry receipt");
    let crossed = m
        .core
        .list_scroll_position(list)
        .expect("both native offsets installed");
    assert_eq!(crossed.index, position.index + 1);
    assert_eq!(crossed.offset, Points(12.0) + small);
    let mapping = m.chat.read(|_, rows, _| rows.mapping());
    for _ in 0..2 {
        let input = m.sent().expect("each movement paused the reader");
        assert!(matches!(input, Input::Scrolled(map, Reading::Paused, INSIDE) if map == mapping));
        m.chat.fixture_input(&input);
    }
    assert!(
        m.quiet(),
        "neither unmeasured delta reported a message position"
    );
    m.settle();
    m.change(Change::Open(true));
    assert_eq!(
        m.position(),
        position,
        "the second delta belonged to the adjacent row, not the last verified message"
    );
}

#[test]
fn a_downward_sample_from_the_old_bottom_is_not_a_newer_edge_after_a_height_only_resize() {
    let mut m = Mounted::ending_at(1, 1000);
    m.scroll(m.end() - 320.0);
    m.reading(INSIDE);
    let old = m.sample_to(m.end());
    assert!(old.delta.y.0 > 0.0);
    assert_eq!(old.offset.y, old.content_size.height - old.size.height);
    m.core.set_viewport(Size::new(Points(480.0), Points(320.0)));
    m.settle();
    let new = m.core.measure(m.list()).expect("resized list").frame.size;
    assert_eq!(new.width, old.size.width);
    assert_ne!(new.height, old.size.height);
    // The fresh look finds the taller viewport at the end; the stale sample still follows nothing.
    m.stale_size_reading(old, END);
    assert!(
        m.button("Latest ↓").is_some(),
        "old bottom did not resume following"
    );
    m.chat.fixture_update(|threads, _| {
        assert!(
            threads.requests().is_empty(),
            "old bottom did not request a history page"
        );
    });
}

#[test]
fn page_down_walks_an_evicted_edge_but_follows_at_the_true_end() {
    let mut m = Mounted::new(4);
    let end = m.end();
    m.key("PageDown");
    while let Ok(input) = m.sent() {
        assert!(
            matches!(input, Input::Scrolled(_, Reading::Following, END)),
            "PageDown at the true end cannot pause the reader"
        );
        m.chat.fixture_input(&input);
    }
    m.chat.fixture_update(|_, runs| {
        runs.apply_state(RunId(7), MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run: RunId(7),
                delta: "a new answer\nanother line\na third line\none more line".into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    let grown = m.physical_sample();
    assert!(m.end() > end + 20.0, "the answer moved the true end");
    assert!(
        (grown.offset.y.0 - m.end()).abs() <= 1.0,
        "the first PageDown preserved following through answer growth"
    );
    assert!(
        !m.saw_latest,
        "Latest must not flash while already following"
    );
    m.key("PageUp");
    let reading = m.reading(INSIDE);
    m.chat.fixture_update(|threads, _| {
        threads.older_events();
        reply(threads, &older(Some(51)), 50..=50, None);
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (50, 249));
    m.assert_at(reading);

    let page_to_edge = |m: &mut Mounted| {
        for _ in 0..4 {
            m.key("PageDown");
            let mut edge_reading = None;
            while let Ok(input) = m.sent() {
                let Input::Scrolled(_, reading, edge) = input else {
                    panic!("PageDown walked history, not Latest");
                };
                if edge == END {
                    assert_eq!(
                        edge_reading.replace(reading),
                        None,
                        "one intent at the newer edge"
                    );
                } else {
                    assert_eq!(edge, INSIDE, "PageDown cannot request older history");
                }
                m.chat.fixture_input(&input);
            }
            if let Some(reading) = edge_reading {
                return reading;
            }
        }
        panic!("PageDown did not reach the newer edge from one viewport away");
    };
    let Reading::At(anchor) = page_to_edge(&mut m) else {
        panic!("the loaded end is still a reading position");
    };
    m.chat.fixture_update(|threads, _| {
        reply(
            threads,
            &PageOf::EventsAfter {
                thread: MAIN,
                after: EventId(249),
            },
            250..=250,
            None,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (51, 250));
    m.assert_at(anchor);
    assert_eq!(page_to_edge(&mut m), Reading::Following);
    m.chat.fixture_update(|threads, _| {
        assert!(
            threads.requests().is_empty(),
            "the true end needs no wire request"
        );
    });
    assert_eq!(m.button("Latest ↓"), None);
}

fn apply_reader_inputs(m: &mut Mounted) {
    m.settle();
    while let Ok(input) = m.inputs.try_recv() {
        m.chat.fixture_input(&input);
    }
}

/// Replies to `expected` with work notes, which draw no row of their own.
fn reply_unseen(
    threads: &mut Threads,
    expected: &PageOf,
    ids: RangeInclusive<u64>,
    next: Option<u64>,
) {
    let request = request(threads, expected);
    threads.receive(
        DataToShell::Page {
            request,
            thread: MAIN,
            events: ids
                .rev()
                .map(|id| PageEvent {
                    id: EventId(id),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::Note,
                    text: String::new(),
                    cut: false,
                    written: false,
                })
                .collect(),
            next: next.map(EventId),
        },
        1,
    );
}

/// Leaves 1..=200 of 300 events loaded, so newer history is left to load.
fn evict_the_newest(m: &mut Mounted) {
    m.chat.fixture_update(|threads, _| {
        for before in [101, 51] {
            threads.older_events();
            let next = (before > 51).then_some(before - 50);
            reply(
                threads,
                &older(Some(before)),
                before - 50..=before - 1,
                next,
            );
        }
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (1, 200), "the newest hundred are evicted");
}

fn no_page_is_asked_for(m: &Mounted, why: &str) {
    m.chat.fixture_update(|threads, _| {
        assert!(!threads.reading(), "{why}");
        assert!(threads.requests().is_empty(), "{why}");
    });
}

/// At a clamp that a page's reply left in view, nothing more loads until the reader moves toward it.
fn only_a_notch_toward_the_clamp_pages(m: &mut Mounted, toward: f32) {
    let clamp = m.physical_sample().offset.y;
    no_page_is_asked_for(m, "an idle clamp cannot chain another page");
    m.notch(-toward);
    no_page_is_asked_for(m, "a notch away from the clamp cannot page it");
    m.notch(toward);
    assert_eq!(
        m.physical_sample().offset.y,
        clamp,
        "a notch at the clamp moved nothing"
    );
    m.chat.fixture_update(|threads, _| {
        assert!(threads.reading(), "a notch at the clamp loads one page");
    });
    m.change(Change::Publish);
}

#[test]
fn an_older_page_that_leaves_the_list_clamped_waits_for_the_reader() {
    let mut m = Mounted::ending_at(4, 300);
    m.scroll(120.0);
    apply_reader_inputs(&mut m);
    m.scroll(0.0);
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    for first in [101, 91] {
        m.chat.fixture_update(|threads, _| {
            reply_unseen(
                threads,
                &older(Some(first)),
                first - 10..=first - 1,
                Some(first - 10),
            );
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        // The reader's row is restored under its day's line; a clamp puts the start back in view.
        m.move_to(0.0);
        apply_reader_inputs(&mut m);
        assert_eq!(m.physical_sample().offset.y, px(0.0));
        only_a_notch_toward_the_clamp_pages(&mut m, -1.0);
    }
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(81)));
    });
}

/// Scrolls to the newer clamp of 1..=200, loads a page of work notes there, and asks for the
/// next from the clamp. The first notes draw one row; those after it draw nothing more.
fn at_a_newer_clamp_that_pages_leave_in_view() -> Mounted {
    let mut m = Mounted::ending_at(4, 300);
    evict_the_newest(&mut m);
    m.scroll(m.end() - 120.0);
    apply_reader_inputs(&mut m);
    m.scroll(m.end());
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    m.chat
        .fixture_update(|threads, _| reply_unseen(threads, &newer_page(200), 201..=210, Some(210)));
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    m.scroll(m.end() - 120.0);
    apply_reader_inputs(&mut m);
    m.scroll(m.end());
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    m
}

fn newer_page(after: u64) -> PageOf {
    PageOf::EventsAfter {
        thread: MAIN,
        after: EventId(after),
    }
}

#[test]
fn a_newer_page_that_leaves_the_list_clamped_waits_for_the_reader() {
    let mut m = at_a_newer_clamp_that_pages_leave_in_view();
    for last in [210, 220] {
        m.chat.fixture_update(|threads, _| {
            reply_unseen(
                threads,
                &newer_page(last),
                last + 1..=last + 10,
                Some(last + 10),
            );
        });
        m.change(Change::Publish);
        let looked = m.sent().expect("the list is looked at where it settled");
        assert!(
            matches!(looked, Input::Scrolled(_, _, END)),
            "the reply left the list at its clamp"
        );
        m.chat.fixture_input(&looked);
        apply_reader_inputs(&mut m);
        only_a_notch_toward_the_clamp_pages(&mut m, 1.0);
    }
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &newer_page(230));
    });
}

#[test]
fn a_notch_while_a_page_is_pending_waits_for_the_reader_to_reach_the_edge() {
    let mut m = Mounted::new(2);
    m.scroll(0.0);
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    m.notch(-1.0);
    m.notch(-1.0);
    m.chat.fixture_update(|threads, _| {
        reply(threads, &older(Some(151)), 101..=150, Some(101));
    });
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    assert!(
        m.physical_sample().offset.y.0 > 0.0,
        "the page restored the reader below it"
    );
    no_page_is_asked_for(&m, "the reader is not at the edge the notches wanted");
    m.move_to(0.0);
    m.notch(1.0);
    no_page_is_asked_for(&m, "the reader turned round");
    m.notch(-1.0);
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(101)));
    });
}

#[test]
fn a_notch_while_a_page_is_pending_loads_one_more_page_at_the_clamp() {
    let mut m = at_a_newer_clamp_that_pages_leave_in_view();
    m.notch(1.0);
    m.notch(1.0);
    for (last, owed) in [(210, true), (220, false)] {
        m.chat.fixture_update(|threads, _| {
            reply_unseen(
                threads,
                &newer_page(last),
                last + 1..=last + 10,
                Some(last + 10),
            );
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        m.chat.fixture_update(|threads, _| {
            assert_eq!(
                threads.reading(),
                owed,
                "the notches made while a page was pending count once"
            );
        });
        m.change(Change::Publish);
    }
}

#[test]
fn a_notch_while_a_refresh_is_in_flight_pages_once_the_reader_is_at_the_edge() {
    let mut m = Mounted::new(1);
    m.scroll(120.0);
    apply_reader_inputs(&mut m);
    let mut refresh = 0;
    m.chat.fixture_update(|threads, _| {
        threads.events_changed(MAIN);
        refresh = request(threads, &older(None));
    });
    m.change(Change::Publish);
    m.scroll(0.0);
    apply_reader_inputs(&mut m);
    m.notch(-1.0);
    m.chat.fixture_update(|threads, _| {
        assert!(threads.reading(), "the refresh is still in flight");
        assert!(
            threads.requests().is_empty(),
            "no read is queued behind the refresh"
        );
        receive_history(threads, refresh, 201..=250, Some(201));
    });
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    no_page_is_asked_for(&m, "the refresh restored the reader's row below the start");
    m.move_to(0.0);
    m.notch(-1.0);
    m.chat.fixture_update(|threads, _| {
        reply(threads, &older(Some(201)), 151..=200, Some(151));
    });
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    no_page_is_asked_for(&m, "one notch at the clamp loads one page");
}

#[test]
fn a_history_that_fits_loads_one_page_for_each_time_it_is_opened() {
    let mut m = Mounted::new(0);
    m.core.set_viewport(Size::new(px(480.0), px(480.0)));
    m.settle();
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(None), 250..=250, Some(250)));
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    assert!(m.end() < 0.0, "the first page fits");
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(Some(250)), 249..=249, Some(249)));
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    assert!(m.end() < 0.0, "the page it was owed still fits");
    no_page_is_asked_for(&m, "a history that fits cannot chain reads");

    m.notch(-1.0);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(Some(249)), 248..=248, Some(248)));
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    no_page_is_asked_for(&m, "one notch loads one page");

    m.chat.fixture_input(&Input::Leave);
    m.change(Change::Open(false));
    m.chat.fixture_input(&Input::Enter);
    m.change(Change::Open(true));
    apply_reader_inputs(&mut m);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(Some(248)), 247..=247, Some(247)));
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    no_page_is_asked_for(&m, "opening it again loads one page more");
}

#[test]
fn a_page_held_back_by_a_refresh_is_loaded_when_the_refresh_lands() {
    // A refresh that starts and lands between two frames is never drawn and changes no row, so
    // no look follows it: the page it held back comes with the reader's next notch.
    for drawn in [true, false] {
        let mut m = Mounted::new(0);
        m.core.set_viewport(Size::new(px(480.0), px(480.0)));
        m.settle();
        m.chat
            .fixture_update(|threads, _| reply(threads, &older(None), 250..=250, Some(250)));
        m.change(Change::Publish);
        let owed = m.sent().expect("the look at the history that fits");
        assert!(matches!(owed, Input::Scrolled(_, _, BOTH)));
        let mut refresh = 0;
        m.chat.fixture_update(|threads, _| {
            threads.events_changed(MAIN);
            refresh = request(threads, &older(None));
        });
        m.chat.fixture_input(&owed);
        if drawn {
            m.change(Change::Publish);
        }
        m.chat.fixture_update(|threads, _| {
            assert!(
                threads.requests().is_empty(),
                "the refresh that started first owns the read"
            );
            receive_history(threads, refresh, 250..=250, Some(250));
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        if !drawn {
            no_page_is_asked_for(&m, "nothing the list shows changed");
            m.notch(-1.0);
        }
        m.chat
            .fixture_update(|threads, _| reply(threads, &older(Some(250)), 249..=249, Some(249)));
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        no_page_is_asked_for(&m, "the page the refresh held back was the only one owed");
    }
}

#[test]
fn a_jump_to_the_newest_stops_heading_for_older_messages() {
    let mut m = Mounted::ending_at(4, 300);
    m.scroll(m.end() - 120.0);
    apply_reader_inputs(&mut m);
    m.chat.fixture_input(&Input::Latest);
    // Only the start in view: a list that fits would have both edges in view.
    let mapping = m.chat.read(|_, rows, _| rows.mapping());
    m.chat
        .fixture_input(&Input::Scrolled(mapping, Reading::Following, START));
    no_page_is_asked_for(&m, "the reader left for the newest messages");
}

/// The engine moves a list no nearer to a clamp than half a point. A reader who stops there has
/// reached the edge, whether a notch that moves nothing or their own motion says so.
#[test]
fn half_a_point_short_of_the_start_is_the_start() {
    let mut m = Mounted::ending_at(4, 300);
    m.scroll(120.0);
    apply_reader_inputs(&mut m);
    m.scroll(0.0);
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    for first in [101, 91] {
        m.chat.fixture_update(|threads, _| {
            reply_unseen(
                threads,
                &older(Some(first)),
                first - 10..=first - 1,
                Some(first - 10),
            );
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        if first == 101 {
            m.move_to(0.5);
            apply_reader_inputs(&mut m);
            assert_eq!(m.physical_sample().offset.y, px(0.5));
            only_a_notch_toward_the_clamp_pages(&mut m, -1.0);
        }
    }
    m.scroll(120.0);
    apply_reader_inputs(&mut m);
    m.scroll(0.5);
    apply_reader_inputs(&mut m);
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(81)));
    });
}

#[test]
fn half_a_point_short_of_the_end_is_the_end() {
    let mut m = at_a_newer_clamp_that_pages_leave_in_view();
    for last in [210, 220] {
        m.chat.fixture_update(|threads, _| {
            reply_unseen(
                threads,
                &newer_page(last),
                last + 1..=last + 10,
                Some(last + 10),
            );
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
        if last == 210 {
            m.move_to(m.end() - 0.5);
            apply_reader_inputs(&mut m);
            assert_eq!(m.physical_sample().offset.y, px(m.end() - 0.5));
            only_a_notch_toward_the_clamp_pages(&mut m, 1.0);
        }
    }
    m.scroll(m.end() - 120.0);
    apply_reader_inputs(&mut m);
    m.scroll(m.end() - 0.5);
    apply_reader_inputs(&mut m);
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &newer_page(230));
    });
}

fn route_wheel(m: &mut Mounted, toward: f32) {
    let event = nsh_core::WheelEvent::new(
        point(px(10.0), px(10.0)),
        point(px(10.0), px(10.0)),
        nsh_core::WheelDelta::Lines(point(0.0, toward * 110.0 / 16.0)),
        nsh_core::keymap::Modifiers::default(),
    );
    m.core
        .component_event(m.list(), EventKind::Wheel, &EventPayload::Wheel(event));
}

/// One notch of a wheel toward an edge. The scroll host moves the list and reports the reader's
/// sample; `ROUTED` also sends the list its wheel event, as a notch over it would.
fn history_wheel<const ROUTED: bool>(m: &mut Mounted, toward: f32) {
    if ROUTED {
        route_wheel(m, toward);
    }
    let wheel = scroll_host(&m.physical_sample());
    scroll::wheel(&wheel, point(px(0.0), px(toward * 110.0)));
    if let Some(y) = wheel.reader.take() {
        let sample = m.sample_to(y.0);
        m.native_reader(sample);
    }
    apply_reader_inputs(m);
}

/// The newest fifty of the messages up to `newest`, in a list `height` tall, with a routed notch
/// just made to its top and the older page it asks for not yet read.
fn notched_to_the_top(height: f32, newest: u64) -> Mounted {
    let mut m = Mounted::ending_at(1, newest);
    m.core
        .set_viewport(Size::new(px(520.0), px(height + LATEST_SLOT)));
    apply_reader_inputs(&mut m);
    // Already near the top, so only reaching it asks for the page.
    m.move_to(1.5);
    m.settle();
    m.scroll(0.75);
    apply_reader_inputs(&mut m);
    let ready = m.physical_sample();
    assert_eq!(ready.size.height, px(height), "the list's own height");
    assert_eq!(ready.offset.y, px(0.75), "just short of the top");
    no_page_is_asked_for(&m, "the notch has not reached the top yet");
    history_wheel::<true>(&mut m, -1.0);
    assert_eq!(m.physical_sample().offset.y, px(0.0), "at the top");
    m
}

/// Answers the one older page asked for with fifty messages of `kind`, and `next` before them.
fn older_page_arrives(m: &mut Mounted, kind: &PageEventKind, next: Option<u64>) {
    let (first, newest) = m.window();
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(Some(first)));
        receive_kind(threads, request, first - 50..=first - 1, next, kind);
    });
    m.change(Change::Publish);
    apply_reader_inputs(m);
    no_page_is_asked_for(m, "the settled page cannot ask on its own");
    assert_eq!(m.window(), (first - 50, newest), "one page more");
}

/// Where the words of the message starting `words` begin in the list's view, while any show.
fn seen_at(m: &Mounted, words: &str) -> f32 {
    let row = m.core.measure(m.word(words)).expect("message");
    let list = m.core.measure(m.list()).expect("list");
    let top = row.page.y.0 - list.page.y.0;
    assert!(
        top < list.frame.size.height.0 && top + row.frame.size.height.0 > 0.0,
        "{words} is out of view at {top}"
    );
    top
}

fn assert_kept(m: &Mounted, words: &str, before: f32) {
    let after = seen_at(m, words);
    assert!(
        (before - after).abs() <= 1.0,
        "{words} moved from {before} to {after}"
    );
}

const FIRST_ROW: &str = "Row 201 with";

fn one_older_notch_preserves_the_reader(height: f32) {
    let mut m = notched_to_the_top(height, 250);
    let before = seen_at(&m, FIRST_ROW);
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    older_page_arrives(&mut m, &PageEventKind::User, Some(151));
    assert_kept(&m, FIRST_ROW, before);
}

#[test]
fn one_older_notch_preserves_the_reader_at_102_points() {
    one_older_notch_preserves_the_reader(102.0);
}

#[test]
fn one_older_notch_preserves_the_reader_at_480_points() {
    one_older_notch_preserves_the_reader(480.0);
}

#[test]
fn an_older_page_keeps_the_reader_while_the_wheel_still_moves() {
    let mut m = notched_to_the_top(102.0, 250);
    let before = seen_at(&m, FIRST_ROW);
    m.change(Change::Publish);
    for _ in 0..3 {
        history_wheel::<true>(&mut m, -1.0);
    }
    older_page_arrives(&mut m, &PageEventKind::User, Some(151));
    assert_kept(&m, FIRST_ROW, before);

    // Turned back, to where the day's line and then the message itself is cut. An answer above
    // the message stands further off it than the day's line did.
    for y in [40.0, 75.0] {
        let mut m = notched_to_the_top(102.0, 250);
        m.change(Change::Publish);
        m.scroll(y);
        apply_reader_inputs(&mut m);
        let before = seen_at(&m, FIRST_ROW);
        older_page_arrives(&mut m, &PageEventKind::AssistantText, Some(151));
        assert_kept(&m, FIRST_ROW, before);
    }
}

/// The loading line can come in while a wheel's sample is on its way. The engine then refuses the
/// sample, which says nothing of where the reader is, at the top or not.
#[test]
fn an_older_page_keeps_a_reader_whose_last_sample_was_refused() {
    for y in [0.0, 75.0] {
        let mut m = notched_to_the_top(102.0, 250);
        m.change(Change::Publish);
        if y > 0.0 {
            m.scroll(y);
            apply_reader_inputs(&mut m);
        }
        let before = seen_at(&m, FIRST_ROW);
        let mut late = m.physical_sample();
        assert_eq!(late.offset.y, px(y));
        late.delta.y = px(-0.75);
        late.host.push_str(" before");
        m.native_reader(late);
        older_page_arrives(&mut m, &PageEventKind::User, Some(151));
        assert_kept(&m, FIRST_ROW, before);
    }
}

#[test]
fn the_last_older_page_keeps_the_reader_as_the_older_button_goes() {
    let mut m = notched_to_the_top(102.0, 250);
    let before = seen_at(&m, FIRST_ROW);
    m.change(Change::Publish);
    older_page_arrives(&mut m, &PageEventKind::User, None);
    assert_eq!(m.button("Older messages"), None);
    assert_kept(&m, FIRST_ROW, before);
}

#[test]
fn an_older_page_keeps_a_message_taller_than_the_view_in_place() {
    let tall = "A tall message";
    for into in [0.0, 300.0] {
        let mut m = notched_to_the_top(102.0, 1049);
        let mut before = seen_at(&m, tall);
        m.change(Change::Publish);
        if into > 0.0 {
            m.scroll(into);
            before = seen_at(&m, tall);
        }
        apply_reader_inputs(&mut m);
        older_page_arrives(&mut m, &PageEventKind::AssistantText, Some(950));
        assert_kept(&m, tall, before);
    }
}

/// Also on a scaled screen, in a list of a width whose rows don't report the list's width less
/// its sides to the last bit. Mutation: hold a row only where the two are equal.
#[test]
fn a_page_the_older_button_asks_for_keeps_the_reader() {
    for (ratio, pixels) in [(1.0, 480.0), (1.25, 642.0), (1.5, 770.0)] {
        let mut m = Mounted::new(1);
        show_at(&mut m, ratio, pixels);
        m.settle();
        m.scroll(0.75);
        apply_reader_inputs(&mut m);
        let before = seen_at(&m, FIRST_ROW);
        m.press("Older messages");
        apply_reader_inputs(&mut m);
        m.change(Change::Publish);
        older_page_arrives(&mut m, &PageEventKind::User, Some(151));
        assert_kept(&m, FIRST_ROW, before);
    }
}

/// Runs a frame and returns what it mounts on the list, for the wheel's host to apply.
fn list_frame(m: &mut Mounted) -> Vec<MountItem> {
    let list = m.list();
    let mut mounts = Vec::new();
    let mut keep = |item: &MountItem| match item {
        MountItem::ScrollBy { id, .. }
        | MountItem::Command { id, .. }
        | MountItem::ScrollContent { id, .. }
            if *id == list =>
        {
            mounts.push(item.clone());
        }
        _ => {}
    };
    m.flush_with_mounts(Frames::Hold, &mut keep);
    m.core.run_frame(nsh_core::time::now());
    m.flush_with_mounts(Frames::Hold, &mut keep);
    while let Ok(input) = m.sent() {
        m.chat.fixture_input(&input);
    }
    mounts
}

fn mount_on(host: &ThumbHost, mounts: Vec<MountItem>) {
    for item in mounts {
        match item {
            MountItem::ScrollBy { dx, dy, .. } => scroll::scroll_by(host, point(dx, dy)),
            MountItem::Command { command, .. } => scroll::command(host, &command),
            MountItem::ScrollContent { size, .. } => scroll::content(host, size),
            _ => unreachable!("only the list's scrolls are kept"),
        }
    }
}

/// Runs the wheel's frame at `ms` and reports where it took the list.
fn glide(m: &mut Mounted, host: &ThumbHost, ms: f64) {
    host.clock.set(ms);
    scroll::frame(host, ms);
    if let Some(y) = host.reader.take() {
        let (list, applied) = (m.list(), host.state.borrow().applied);
        let from = m.physical_sample().offset.y;
        m.core.set_scroll_offset(list, point(px(0.0), y), applied);
        if m.applied.get(&list).copied().unwrap_or_default() == applied {
            let mut sample = m.physical_sample();
            sample.delta.y = y - from;
            m.native_reader(sample);
        }
    }
}

/// `late`: when the wheel has a frame between the page's commit and the host applying it.
fn an_older_page_keeps_a_turned_wheels_way(late: Option<f64>) {
    let mut m = notched_to_the_top(480.0, 250);
    let before = seen_at(&m, FIRST_ROW);
    m.change(Change::Publish);
    apply_reader_inputs(&mut m);
    let host = scroll_host(&m.physical_sample());
    host.state.borrow_mut().applied = m.applied[&m.list()];
    route_wheel(&mut m, 1.0);
    scroll::wheel_step(&host, point(px(0.0), px(55.0)));
    m.chat.fixture_update(|threads, _| {
        reply(threads, &older(Some(201)), 151..=200, Some(151));
    });
    m.changes.try_send(Change::Publish).expect("receiver");
    let mut mounts = list_frame(&mut m);
    assert_eq!(m.window(), (151, 250), "one page more");
    assert_kept(&m, FIRST_ROW, before);
    if let Some(ms) = late {
        glide(&mut m, &host, ms);
        assert!(host.state.borrow().y > px(20.0), "the wheel has moved");
        mounts.extend(list_frame(&mut m));
    }
    mount_on(&host, mounts);
    for frame in 10..40 {
        glide(&mut m, &host, f64::from(frame) * 8.0);
        let mounts = list_frame(&mut m);
        mount_on(&host, mounts);
    }
    assert_kept(&m, FIRST_ROW, before - 55.0);
}

#[test]
fn an_older_page_lets_a_turned_wheel_glide_on() {
    for late in [None, Some(75.0)] {
        an_older_page_keeps_a_turned_wheels_way(late);
    }
}

/// The numbers of the "Row N" messages in the list's view.
fn rows_in_view(m: &Mounted) -> Vec<u64> {
    let list = m.core.measure(m.list()).expect("list");
    let row = |(&id, text): (&NodeId, &Arc<AttributedText>)| {
        let number = text.text.strip_prefix("Row ")?.split(' ').next()?;
        let row = m.core.measure(id)?;
        let top = row.page.y.0 - list.page.y.0;
        (top < list.frame.size.height.0 && top + row.frame.size.height.0 > 0.0)
            .then(|| number.parse().expect("a row's number"))
    };
    m.text.iter().filter_map(row).collect()
}

/// Wheels toward older messages on every frame, `notches` at a time, with each page read by the
/// frame after it is asked for. Frames run one at a time: nothing settles between notches.
fn a_steady_wheel_shows_every_message(notches: usize) {
    const NEWEST: u64 = 600;
    const OLDEST: u64 = 401;
    let mut m = Mounted::ending_at(1, NEWEST);
    m.core
        .set_viewport(Size::new(px(700.0), px(290.0 + LATEST_SLOT)));
    apply_reader_inputs(&mut m);
    let mut seen: std::collections::BTreeSet<_> = rows_in_view(&m).into_iter().collect();
    let mut asked = None;
    for _ in 0..400 {
        for _ in 0..notches {
            let at = m.physical_sample().offset.y;
            let wheel = scroll_host(&m.physical_sample());
            route_wheel(&mut m, -1.0);
            scroll::wheel(&wheel, point(px(0.0), px(-110.0)));
            if let Some(y) = wheel.reader.take() {
                m.move_to(y.0);
                let mut sample = m.physical_sample();
                sample.delta.y = y - at;
                m.native_reader(sample);
            }
            m.flush(Frames::Hold);
            while let Ok(input) = m.sent() {
                m.chat.fixture_input(&input);
            }
        }
        let first = m.window().0;
        m.chat.fixture_update(|threads, _| {
            if let Some(request) = asked.take() {
                receive_history(threads, request, first - 50..=first - 1, Some(first - 50));
            }
            if threads.reading() && first > OLDEST {
                asked = Some(request(threads, &older(Some(first))));
            }
        });
        m.changes.try_send(Change::Publish).expect("receiver");
        m.flush(Frames::Hold);
        m.core.run_frame(nsh_core::time::now());
        m.flush(Frames::Hold);
        seen.extend(rows_in_view(&m));
        if seen.contains(&OLDEST) {
            break;
        }
    }
    let missed: Vec<_> = (OLDEST..=NEWEST).filter(|id| !seen.contains(id)).collect();
    assert!(
        missed.is_empty(),
        "{notches} notches a frame never showed {missed:?}"
    );
}

#[test]
fn a_steady_wheel_shows_every_message_as_older_pages_arrive() {
    for notches in [1, 2] {
        a_steady_wheel_shows_every_message(notches);
    }
}

/// Wheels toward an edge, one notch a frame, with each page read three frames after it is asked
/// for: the pages land before the wheel gets to the end of what is loaded.
fn a_steady_wheel_carries_on(toward: f32) {
    let mut m = Mounted::ending_at(4, 300);
    if toward > 0.0 {
        evict_the_newest(&mut m);
    }
    m.scroll(m.end() / 2.0);
    apply_reader_inputs(&mut m);
    let (mut asked, mut pages) = (None, 0);
    while pages < 2 {
        let at = m.physical_sample().offset.y;
        let left = if toward > 0.0 { m.end() - at.0 } else { at.0 };
        assert!(left > 110.0, "page {pages} is late: {left} points left");
        history_wheel::<true>(&mut m, toward);
        let (first, last) = m.window();
        m.chat.fixture_update(|threads, _| {
            if let Some((request, 0)) = asked {
                let (ids, next) = if toward > 0.0 {
                    (last + 1..=last + 50, last + 50)
                } else {
                    (first - 50..=first - 1, first - 50)
                };
                receive_history(threads, request, ids, Some(next));
                (asked, pages) = (None, pages + 1);
            } else if let Some((_, frames)) = &mut asked {
                *frames -= 1;
            } else if threads.reading() {
                let page = if toward > 0.0 {
                    newer_page(last)
                } else {
                    older(Some(first))
                };
                asked = Some((request(threads, &page), 2));
            }
        });
        m.change(Change::Publish);
        apply_reader_inputs(&mut m);
    }
    assert!(asked.is_none(), "every page asked for has landed");
    no_page_is_asked_for(&m, "a reader who stops asks for no page after it");
}

#[test]
fn a_steady_wheel_carries_on_as_pages_arrive() {
    for toward in [-1.0, 1.0] {
        a_steady_wheel_carries_on(toward);
    }
}

/// A frame puts the reader back by the list's index, and a newer page landing in that frame evicts
/// the rows above it.
#[test]
fn a_newer_page_in_the_frame_that_restores_the_reader_keeps_them_in_place() {
    let mut m = Mounted::ending_at(4, 300);
    evict_the_newest(&mut m);
    m.scroll(m.end() - 120.0);
    apply_reader_inputs(&mut m);
    m.scroll(m.end());
    apply_reader_inputs(&mut m);
    let top = rows_in_view(&m)
        .into_iter()
        .min()
        .expect("a message in view");
    let words = format!("Row {top} with");
    let before = seen_at(&m, &words);
    m.changes.try_send(Change::Publish).expect("receiver");
    list_frame(&mut m);
    assert_kept(&m, &words, before);
    m.chat.fixture_update(|threads, _| {
        reply(threads, &newer_page(200), 201..=250, Some(250));
    });
    m.changes.try_send(Change::Publish).expect("receiver");
    list_frame(&mut m);
    assert_eq!(m.window(), (51, 250), "the newer page landed");
    assert_kept(&m, &words, before);
}

const SWEEP_FIRST: u64 = 505;
const SWEEP_LAST: u64 = 1004;

#[derive(PartialEq)]
enum Arrived {
    Nothing,
    /// The next page toward the edge the sweep heads for.
    Page,
    /// Rows a refresh took from the window, read back.
    Refreshed,
}

/// Where a sweep is heading, and whether a refresh has landed since its last page.
struct Sweep {
    newer: bool,
    after_refresh: bool,
}

/// Answers the one read the list may have asked for: the next contiguous page of the stored
/// history, or after a refresh the rows it dropped below the window.
fn answer_sweep_read(m: &Mounted, sweep: &Sweep) -> Arrived {
    let &Sweep {
        newer,
        after_refresh,
    } = sweep;
    let (first, last) = m.window();
    let mut arrived = Arrived::Nothing;
    m.chat.fixture_update(|threads, _| {
        for msg in threads.requests() {
            let DataToBrain::PageRequest { request, page } = msg else {
                panic!("unexpected history request");
            };
            assert!(arrived == Arrived::Nothing, "one request for this approach");
            if after_refresh
                && let PageOf::Events {
                    before: Some(before),
                    ..
                } = page
                && before.0 > first
            {
                let rows = (before.0 - 50).max(first)..=before.0 - 1;
                receive_history(threads, request, rows, None);
                arrived = Arrived::Refreshed;
                continue;
            }
            let (expected, ids, next) = if newer {
                let end = (last + 50).min(SWEEP_LAST);
                (
                    newer_page(last),
                    last + 1..=end,
                    (end != SWEEP_LAST).then_some(end),
                )
            } else {
                let start = (first - 50).max(SWEEP_FIRST);
                (
                    older(Some(first)),
                    start..=first - 1,
                    (start != SWEEP_FIRST).then_some(start),
                )
            };
            assert_eq!(page, expected, "next contiguous history cursor");
            receive_history(threads, request, ids, next);
            arrived = Arrived::Page;
        }
    });
    arrived
}

/// Wheels through 500 stored events to each end, with a refresh landing on the way. Every page
/// loads from one approach to its edge, in order, and none loads with the reader elsewhere.
fn sweep_history_by_wheel<const ROUTED: bool>() {
    let mut m = Mounted::ending_at(1, SWEEP_LAST);
    for toward in [-1.0, 1.0] {
        let newer = toward > 0.0;
        let mut seen = std::collections::BTreeSet::new();
        let (mut refreshed, mut reached_end) = (false, false);
        let mut sweep = Sweep {
            newer,
            after_refresh: false,
        };
        let mut clamped = 0;
        for _ in 0..1000 {
            let (first, last) = m.window();
            seen.extend(first..=last);
            let target = if newer { m.end() } else { 0.0 };
            let y = m.physical_sample().offset.y.0;
            assert!(target >= 0.0, "the window is taller than its viewport");
            let at_clamp = (y - target).abs() <= 0.5;
            if at_clamp
                && (if newer {
                    last == SWEEP_LAST
                } else {
                    first == SWEEP_FIRST
                })
            {
                reached_end = true;
                break;
            }

            let refreshing = !refreshed
                && (if newer {
                    last == SWEEP_FIRST + 349
                } else {
                    first == SWEEP_LAST - 99
                })
                && (y - target).abs() <= super::reading::AHEAD + 110.0;
            let mut refresh = 0;
            if refreshing {
                m.chat.fixture_update(|threads, _| {
                    threads.events_changed(MAIN);
                    refresh = request(threads, &older(None));
                });
                m.change(Change::Publish);
            }
            history_wheel::<ROUTED>(&mut m, toward);
            if refreshing {
                m.chat.fixture_update(|threads, _| {
                    let newest = SWEEP_LAST - 49;
                    receive_history(threads, refresh, newest..=SWEEP_LAST, Some(newest));
                });
                m.change(Change::Publish);
                apply_reader_inputs(&mut m);
                (refreshed, sweep.after_refresh) = (true, true);
            }

            let arrived = answer_sweep_read(&m, &sweep);
            if arrived != Arrived::Nothing {
                m.change(Change::Publish);
                apply_reader_inputs(&mut m);
            }
            if arrived == Arrived::Page {
                let offset = m.physical_sample().offset.y.0;
                assert!(
                    if newer {
                        offset < m.end()
                    } else {
                        offset > 0.0
                    },
                    "one page restores the long reader away from the active edge"
                );
                m.chat.fixture_update(|threads, _| {
                    assert!(threads.requests().is_empty(), "no unattended second read");
                });
                sweep.after_refresh = false;
            }
            clamped = if arrived == Arrived::Nothing && at_clamp {
                clamped + 1
            } else {
                0
            };
            assert!(
                clamped <= 1,
                "the wheel stalled at {first}..={last}, {y} of {target}; newer={newer}, \
                 after_refresh={}",
                sweep.after_refresh
            );
        }
        assert!(
            reached_end,
            "reached the physical end of the complete history"
        );
        assert!(
            (SWEEP_FIRST..=SWEEP_LAST).all(|id| seen.contains(&id)),
            "both ends and every intermediate page"
        );
        assert!(
            refreshed,
            "a refresh lands during each direction's approach"
        );
    }
}

#[test]
fn wheel_sweeps_past_refreshed_edges_in_both_directions() {
    sweep_history_by_wheel::<false>();
}

#[test]
fn routed_wheel_sweeps_past_refreshed_edges_in_both_directions() {
    sweep_history_by_wheel::<true>();
}

#[test]
fn wheel_can_request_older_history_when_the_edge_arrives_before_its_geometry() {
    let mut m = Mounted::new(1);
    m.scroll(0.0);
    apply_reader_inputs(&mut m);
    let mut in_flight = 0;
    m.chat
        .fixture_update(|threads, _| in_flight = request(threads, &older(Some(201))));
    m.change(Change::Publish);
    m.chat
        .fixture_update(|threads, _| receive_history(threads, in_flight, 151..=200, Some(151)));
    m.change(Change::Publish);
    assert_eq!(m.window(), (151, 250));

    let wheel = scroll_host(&m.physical_sample());
    scroll::wheel(&wheel, point(px(0.0), px(-20_000.0)));
    let clamp = wheel.state.borrow().y;
    assert_eq!(clamp, px(0.0), "the wheel reached the top");
    let mut sample = m.sample_to(clamp.0);
    assert!(sample.delta.y.0 < 0.0, "wheel crosses newly loaded history");
    sample.geometry_available = false;
    m.native_reader(sample);
    apply_reader_inputs(&mut m);
    scroll::wheel(&wheel, point(px(0.0), px(-110.0)));
    assert_eq!(
        wheel.state.borrow().y,
        clamp,
        "no new native motion at the clamp"
    );
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(151)));
    });
}

#[test]
fn thumb_can_request_newer_history_at_a_clamp_without_current_geometry() {
    let mut m = Mounted::new(4);
    m.chat.fixture_update(|threads, _| {
        threads.older_events();
        reply(threads, &older(Some(51)), 50..=50, Some(50));
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (50, 249), "the newest message was evicted");
    m.scroll(m.end() - 400.0);
    apply_reader_inputs(&mut m);
    let thumb = scroll_host(&m.physical_sample());
    scroll::thumb_begin(&thumb);
    scroll::thumb_move(&thumb, point(px(0.0), px(240.0)));
    let clamp = thumb.state.borrow().y;
    assert!((clamp.0 - m.end()).abs() < 1.0, "the thumb reached the end");
    let mut sample = m.sample_to(clamp.0);
    assert!(sample.delta.y.0 > 0.0, "the thumb moved to its bottom stop");
    sample.geometry_available = false;
    m.native_reader(sample);
    apply_reader_inputs(&mut m);
    scroll::thumb_move(&thumb, point(px(0.0), px(260.0)));
    assert_eq!(
        thumb.state.borrow().y,
        clamp,
        "the held thumb cannot move past its stop"
    );
    scroll::thumb_end(&thumb);
    m.chat.fixture_update(|threads, _| {
        let _ = request(
            threads,
            &PageOf::EventsAfter {
                thread: MAIN,
                after: EventId(249),
            },
        );
    });
}

#[test]
fn continuing_with_page_up_and_home_requests_the_next_older_page_not_a_duplicate() {
    let mut m = Mounted::new(1);
    m.move_to(160.0);
    m.settle();
    m.key("PageUp");
    apply_reader_inputs(&mut m);
    let mut in_flight = 0;
    m.chat
        .fixture_update(|threads, _| in_flight = request(threads, &older(Some(201))));
    m.key("Home");
    apply_reader_inputs(&mut m);
    m.chat.fixture_update(|threads, _| {
        assert!(
            threads.requests().is_empty(),
            "one outstanding read owns the edge"
        );
        receive_history(threads, in_flight, 151..=200, Some(151));
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (151, 250));
    m.key("Home");
    apply_reader_inputs(&mut m);
    m.chat.fixture_update(|threads, _| {
        let _ = request(threads, &older(Some(151)));
    });
}

#[test]
fn older_pages_through_a_short_notice_only_window_then_a_short_message_window() {
    let mut m = Mounted::new(0);
    let notice = |threads: &mut Threads, expected: &PageOf, id: u64| {
        let request = request(threads, expected);
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(id),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::SceneStep,
                    text: "Diagram".into(),
                    cut: false,
                    written: false,
                }],
                next: Some(EventId(id)),
            },
            1,
        );
    };
    m.chat
        .fixture_update(|threads, _| notice(threads, &older(None), 80));
    m.change(Change::Publish);
    assert!(m.end() <= 0.0, "no scrolling gesture is possible");
    let input = m
        .sent()
        .expect("a window that fits is owed one page as it opens");
    assert!(matches!(
        input,
        Input::Scrolled(_, Reading::Following, BOTH)
    ));
    m.chat.fixture_input(&input);
    m.chat
        .fixture_update(|threads, _| notice(threads, &older(Some(80)), 79));
    m.change(Change::Publish);
    assert!(m.quiet(), "the page that arrived asks for no other");
    let older_button = m
        .button("Older messages")
        .expect("mounted at the leading edge");
    assert!(
        m.focus_stops().contains(&older_button),
        "Tab reaches the fully visible Older button"
    );
    m.press("Older messages");
    let input = m
        .sent()
        .expect("Older works without a stored message anchor");
    assert!(matches!(input, Input::Scrolled(_, Reading::Paused, START)));
    m.chat.fixture_input(&input);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(Some(79)), 78..=78, Some(78)));
    m.change(Change::Publish);
    assert!(m.end() <= 0.0, "the page with a message still fits");
    let accept = |m: &mut Mounted, expected_edge| {
        let input = m
            .sent()
            .expect("anchored receipt on the page with a message");
        let Input::Scrolled(mapping, reading, edge) = input else {
            panic!("expected the fitting page's reading position");
        };
        assert_eq!(
            (mapping, reading, edge),
            (
                m.chat.read(|_, rows, _| rows.mapping()),
                Reading::At(HistoryAnchor {
                    event: EventId(78),
                    offset: 0.0
                }),
                expected_edge
            )
        );
        assert!(m.quiet(), "one receipt at each stage");
        m.chat.fixture_input(&input);
    };
    accept(&mut m, BOTH);
    m.chat.fixture_update(|threads, _| {
        assert!(threads.requests().is_empty(), "no page without the reader");
    });
    m.press("Older messages");
    accept(&mut m, START);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(Some(78)), 77..=77, None));
    m.change(Change::Publish);
    assert_eq!(m.window(), (77, 80));
    assert_eq!(m.button("Older messages"), None);
}

#[test]
fn retiring_hidden_chat_drops_mounted_history_and_live_text_without_a_display_frame() {
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 7..=7, None);
        runs.apply_state(RunId(7), MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run: RunId(7),
                delta: "private preview".into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    m.change(Change::Active(false));
    m.chat.fixture_input(&Input::Leave);
    let sensitive = [
        "Row 7 with text that wraps at a narrow width.",
        "private preview",
    ];
    for marker in sensitive {
        assert!(
            m.words().iter().any(|text| text.contains(marker)),
            "inactive host still owns the text before retirement"
        );
        assert!(m.props.values().any(|p| {
            p.accessibility
                .label
                .as_deref()
                .is_some_and(|label| label.contains(marker))
        }));
    }
    m.changes.try_send(Change::Publish).expect("queued refresh");
    m.flush(Frames::Hold);
    assert!(
        m.core.wants_frame(),
        "a refresh was already waiting on a display frame"
    );
    m.chat.disconnected();
    m.changes
        .try_send(Change::Publish)
        .expect("retirement invalidation");
    m.flush(Frames::Hold);
    assert_eq!(m.words(), ["Conversation history is unavailable."]);
    for marker in sensitive {
        assert!(m.text.values().all(|text| !text.text.contains(marker)));
        assert!(m.props.values().all(|p| {
            p.accessibility
                .label
                .as_deref()
                .is_none_or(|label| !label.contains(marker))
        }));
    }
    m.change(Change::Active(true));
    assert_eq!(
        m.words(),
        ["Conversation history is unavailable."],
        "a deferred refresh cannot revive the retired text"
    );
}

fn store_answer(m: &mut Mounted, run: RunId, id: u64, text: &str) {
    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        let mut events = vec![PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: Some(run),
            kind: PageEventKind::AssistantText,
            text: text.into(),
            cut: false,
            written: false,
        }];
        events.extend(threads.events.iter().cloned());
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events,
                next: None,
            },
            1,
        );
    });
}

#[test]
fn latest_reaches_the_bottom_of_an_answer_that_finished_out_of_view() {
    let mut m = stored(&[(PageEventKind::User, &"A line to read.\n".repeat(50))]);
    m.core.set_viewport(Size::new(px(480.0), px(1800.0)));
    stream(&mut m, "First line.");
    m.change(Change::Publish);
    m.core.set_viewport(Size::new(px(480.0), px(240.0)));
    m.settle();
    m.scroll(160.0);
    let at = m.reading(INSIDE);
    let answer = format!("First line.{}", "\nMore lines.".repeat(40));
    store_answer(&mut m, RunId(7), 2, &answer);
    m.change(Change::Publish);
    m.assert_at(at);
    m.press("Latest ↓");
    let list = m.core.measure(m.list()).unwrap();
    let copy = m.core.measure(m.control(COPY_ANSWER).unwrap()).unwrap();
    assert_eq!(
        copy.page.y + copy.frame.size.height + px(super::LIST_BOTTOM),
        list.page.y + list.frame.size.height
    );
}

#[test]
fn finishing_an_answer_never_shrinks_the_list_past_the_older_passage_being_read() {
    let mut m = Mounted::new(0);
    m.chat
        .fixture_update(|threads, _| reply(threads, &older(None), 1..=1, None));
    m.change(Change::Publish);
    let start = |m: &mut Mounted, run, text: &str| {
        m.chat.fixture_update(|_, runs| {
            runs.apply_state(run, MAIN, Phase::Answering, None);
            runs.apply_data(
                DataToShell::AssistantText {
                    run,
                    delta: text.into(),
                },
                1,
            );
        });
        m.change(Change::Publish);
    };
    let answer = "A long answer with several lines. ".repeat(60);
    start(&mut m, RunId(7), &answer);
    store_answer(&mut m, RunId(7), 2, &answer);
    m.change(Change::Publish);
    start(&mut m, RunId(8), "Later answer");
    m.scroll(m.end() - 180.0);
    let at = m.reading(INSIDE);
    assert_eq!(at.event, EventId(2));
    for width in [350.0, 480.0] {
        m.core.set_viewport(Size::new(px(width), px(240.0)));
        m.settle();
    }
    m.assert_at(at);
    let list = m.list();
    let sample = m.physical_sample();
    let bottom = sample.offset.y + sample.size.height;
    store_answer(&mut m, RunId(8), 3, "Later answer");
    m.changes.try_send(Change::Publish).expect("mounted list");
    m.flush_with_mounts(Frames::Advance, |item| {
        if let MountItem::ScrollContent { id, size } = item
            && *id == list
        {
            assert!(
                size.height >= bottom,
                "{size:?} clips the viewport at {bottom:?}"
            );
        }
    });
    assert_eq!(m.window(), (1, 3), "the new answer is stored");
    m.assert_at(at);
}

#[test]
fn selected_words_survive_the_end_of_an_answer_and_its_storage_handoff() {
    use nsh_core::selection::{SelectionModel, SelectionTexts, TextPosition};

    struct Prose<'a>(&'a Mounted, NodeId);
    impl SelectionTexts for Prose<'_> {
        fn len(&self) -> usize {
            1
        }
        fn content(&self, _: usize) -> &str {
            &self.0.text[&self.1].text
        }
        fn key(&self, _: usize) -> u64 {
            u64::from(self.1)
        }
        fn attributed(&self, _: usize) -> Option<&AttributedText> {
            Some(&self.0.text[&self.1])
        }
        fn frame(&self, _: usize) -> nsh_core::geometry::Bounds<Points> {
            self.0.core.measure(self.1).unwrap().frame
        }
        fn offset_at(&self, _: usize, _: Point<Points>) -> u32 {
            unreachable!()
        }
    }
    let mut m = stored(&[(PageEventKind::User, "Earlier message")]);
    stream(&mut m, "The kettle is warm");
    m.change(Change::Publish);
    let owner = |m: &Mounted| {
        m.above(m.word("kettle"))
            .into_iter()
            .rfind(|id| m.props.get(id).is_some_and(|p| p.selectable_view))
            .unwrap()
    };
    let area = owner(&m);
    let mut selection = SelectionModel::new();
    selection.select_range(
        &Prose(&m, m.word("kettle")),
        TextPosition::new(0, 4),
        TextPosition::new(0, 10),
    );
    assert!(m.core.component_event(
        area,
        EventKind::SelectionChange,
        &EventPayload::Map(vec![("text", PayloadValue::Str("kettle".into()))]),
    ));
    stream(&mut m, " now.");
    m.change(Change::Publish);
    for save in [false, true] {
        let node = m.word("kettle");
        let highlighted = (u64::from(node), Arc::clone(&m.text[&node]));
        if save {
            store_answer(&mut m, RunId(7), 2, "The kettle is warm now.");
        } else {
            m.chat.fixture_update(|_, runs| {
                runs.apply_state(RunId(7), MAIN, Phase::Done, None);
            });
        }
        m.change(Change::Publish);
        assert_eq!(owner(&m), area, "selection area retired (saved: {save})");
        let prose = Prose(&m, m.word("kettle"));
        selection.reconcile(
            m.props[&area].native_id.as_deref(),
            &prose,
            std::iter::once(Some(highlighted)),
        );
        assert_eq!(selection.text(&prose), "kettle");
    }
}

#[test]
fn the_active_message_cursor_survives_the_live_answers_storage_handoff() {
    let mut m = Mounted::new(0);
    let run = RunId(7);
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 1..=1, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: "Live words".into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    m.key("ArrowUp");
    assert_eq!(m.selected_message(), "Kumo: Live words");
    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(2),
                    created_ms: 0,
                    run: Some(run),
                    kind: PageEventKind::AssistantText,
                    text: "Stored words".into(),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.selected_message(), "Kumo: Stored words");
    m.key("ArrowUp");
    assert_eq!(
        m.selected_message(),
        "You: Row 1 with text that wraps at a narrow width."
    );
}

fn focused_live_code() -> (Mounted, NodeId) {
    let mut m = stored(&[(PageEventKind::User, "Earlier message")]);
    m.core.set_viewport(Size::new(px(700.0), px(600.0)));
    stream(&mut m, "```\nlet x = 1;\n```\n\nLive words.");
    m.change(Change::Publish);
    let copy = m.control("Copy code").expect("live code block");
    m.core.set_input_modality(InputModality::Keyboard);
    m.core.set_states(copy, state::FOCUSED);
    m.settle();
    m.focused.clear();
    (m, copy)
}

#[test]
fn the_finishing_answers_code_focus_returns_to_its_message_without_pressing() {
    let (mut m, copy) = focused_live_code();
    let before = m.physical_sample().offset.y;
    let moves = m.applied.get(&m.list()).copied();
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.changes.try_send(Change::Publish).unwrap();
    m.flush(Frames::Hold);
    assert!(m.core.measure(copy).is_none());
    let list = m.list();
    assert_eq!(m.focused, [list]);
    assert_eq!(m.selected_message(), "Kumo: Final words.");
    assert_eq!(m.physical_sample().offset.y, before);
    assert_eq!(m.applied.get(&list).copied(), moves);
    assert!(!m.core.listens(list, EventKind::Press));
    for (key, event) in [("Enter", "Enter"), ("Space", " ")] {
        assert!(!m.core.key_captured(
            list,
            Some(&Keystroke::parse(key, Os::Windows).expect("valid key")),
        ));
        m.key(event);
    }
    assert_eq!(m.selected_message(), "Kumo: Final words.");
    assert!(m.inputs.is_empty());
    m.core
        .set_states(m.control_labelled("Message box"), state::FOCUSED);
    m.settle();
    assert_eq!(m.focused, [list], "no delayed second move");
}

#[test]
fn the_finishing_answer_leaves_settled_message_box_focus_alone() {
    let (mut m, copy) = focused_live_code();
    m.core.set_states(copy, 0);
    m.core
        .set_states(m.control_labelled("Message box"), state::FOCUSED);
    m.settle();
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.change(Change::Publish);
    assert!(m.core.measure(copy).is_none());
    assert!(m.focused.is_empty(), "{:?}", m.focused);
}

#[test]
fn the_finishing_answer_does_not_take_focus_back_from_the_message_box() {
    let (mut m, copy) = focused_live_code();
    m.core.set_states(copy, 0);
    m.core
        .set_states(m.control_labelled("Message box"), state::FOCUSED);
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.change(Change::Publish);
    assert!(m.core.measure(copy).is_none());
    assert!(m.focused.is_empty(), "{:?}", m.focused);
}

#[test]
fn the_finishing_answer_yields_to_the_box_after_publication_before_commit() {
    let (mut m, copy) = focused_live_code();
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.changes.try_send(Change::Publish).unwrap();
    m.core.run_component_tasks();
    m.core
        .set_states(m.control_labelled("Message box"), state::FOCUSED);
    m.core.set_states(copy, 0);
    m.settle();
    assert!(m.core.measure(copy).is_none());
    assert!(m.focused.is_empty(), "{:?}", m.focused);
}

#[test]
fn the_finishing_answer_does_not_take_focus_on_closing_the_host() {
    let (mut m, _) = focused_live_code();
    m.changes.try_send(Change::Open(false)).unwrap();
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.change(Change::Publish);
    m.change(Change::Open(true));
    assert!(m.focused.is_empty(), "reopening starts without a handoff");
}

#[test]
fn the_finishing_answer_returns_focus_only_once_if_storage_arrives_later() {
    let (mut m, copy) = focused_live_code();
    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(RunId(7), MAIN, Phase::Done, None);
        threads.settled(MAIN, RunId(7));
        threads.run_state(MAIN);
    });
    m.change(Change::Publish);
    assert!(m.core.measure(copy).is_none());
    assert_eq!(m.focused, [m.list()]);
    assert!(m.selected_message().contains("Live words."));
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.change(Change::Publish);
    assert_eq!(m.focused, [m.list()]);
    assert_eq!(m.selected_message(), "Kumo: Final words.");
}

#[test]
fn the_finishing_answer_never_reclaims_focus_for_a_departed_visit() {
    let (mut m, _) = focused_live_code();
    m.changes.try_send(Change::Active(false)).unwrap();
    store_answer(&mut m, RunId(7), 2, "Final words.");
    m.change(Change::Publish);
    m.change(Change::Active(true));
    assert!(m.focused.is_empty(), "the old visit has no say");
}

#[test]
fn finishing_an_answer_keeps_keyboard_focus_on_an_older_code_block() {
    let mut m = Mounted::new(4);
    assert_eq!(m.window(), (51, 250));
    m.chat.fixture_update(|threads, _| {
        let last = &mut threads.events[0];
        last.kind = PageEventKind::AssistantText;
        last.text = "```\nlet x = 1;\n```".into();
    });
    let clipboard = Arc::new(MemoryClipboard::new(None));
    m.core
        .set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
    m.core.set_access(Arc::new(nsh_core::access::Access {
        declared: crate::platform::app::app_capabilities(),
        granted: None,
    }));
    stream(&mut m, "Later answer");
    m.change(Change::Publish);
    let copy = m.control("Copy code").expect("code block");
    m.core.set_input_modality(InputModality::Keyboard);
    m.core.set_states(copy, state::FOCUSED);
    m.settle();
    let header = m.parents[&copy];
    assert_eq!(m.styles[&header].0, 1.0);

    m.chat.fixture_update(|threads, runs| {
        let run = RunId(7);
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        let mut events = vec![PageEvent {
            id: EventId(251),
            created_ms: 0,
            run: Some(run),
            kind: PageEventKind::AssistantText,
            text: "Later answer".into(),
            cut: false,
            written: false,
        }];
        events.extend(threads.events.iter().take(49).cloned());
        let next = events.last().map(|e| e.id);
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events,
                next,
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert_eq!(m.window(), (52, 251), "the older answer moved up one row");
    assert_eq!(m.control("Copy code"), Some(copy), "the same Tab stop");
    assert!(m.focus_stops().contains(&copy));
    assert_eq!(m.styles[&header].0, 1.0, "still showing keyboard focus");
    m.press_node(copy);
    assert_eq!(clipboard.text().as_deref(), Some("let x = 1;"));
}

#[test]
fn a_mounted_model_change_names_the_model_as_soon_as_its_catalog_arrives() {
    use kumochi_protocol::message::{
        ConnectionKind, Effort, ModelChoice, ModelInfo, ModelName, ModelSlug,
    };

    let connection = ConnectionKind::ChatGpt;
    let model = ModelSlug::new("gpt-a").unwrap();
    let choice = Some(ModelChoice {
        connection,
        model: model.clone(),
        effort: Effort::Low,
    });
    let mut m = stored(&[(PageEventKind::ModelChanged { choice }, "")]);
    assert!(m.words().contains(&"Now on gpt-a · Low"));
    let info = ModelInfo {
        slug: model,
        display_name: ModelName::new("Luna").unwrap(),
        supported_efforts: None,
    };
    m.chat.set_models(std::iter::once((connection, &info)));
    m.change(Change::Publish);
    assert!(m.words().contains(&"Now on Luna"));
}

/// The line about screenshots moves to another model in its place, and a mounted row follows.
/// Mutation: read the words only when the row is made.
#[test]
fn a_mounted_screenshot_line_follows_the_model_it_names() {
    use kumochi_protocol::message::ModelName;
    use kumochi_shell_core::strings::Text;
    use kumochi_shell_core::threads::ScreenNote;

    let mut m = stored(&[(PageEventKind::User, "hi")]);
    for model in ["Luna", "Terra"] {
        m.chat.fixture_update(|threads, _| {
            let after = threads.events.first().map(|event| event.id);
            threads.set_screen_note_for_tests(ScreenNote {
                thread: MAIN,
                after,
                text: Text::ScreenNoteCan,
                model: ModelName::new(model).unwrap(),
            });
        });
        m.change(Change::Publish);
        let line = format!("At this point, holding to talk could send a screenshot to {model}.");
        assert!(m.words().iter().any(|words| *words == line), "{model}");
    }
}

/// The line going and coming back is no message: nothing around it is announced, a reader above it
/// keeps their place and one at the end stays there, without Latest. Mutations: make the caption a
/// live region; stop following the end.
#[test]
fn a_screenshot_line_taken_back_is_neither_announced_nor_scrolled_to() {
    use kumochi_protocol::message::ModelName;
    use kumochi_shell_core::strings::Text;

    let [luna, terra] = ["Luna", "Terra"].map(|name| ModelName::new(name).unwrap());
    let steps = [
        (Some((Text::ScreenNoteCan, &luna)), Some("Luna")),
        (None, None),
        (Some((Text::ScreenNoteCan, &terra)), Some("Terra")),
    ];
    for above in [false, true] {
        let mut m = Mounted::new(1);
        m.chat.fixture_update(|threads, _| {
            threads.screen_default(Some(MAIN), Some((Text::ScreenNoteCant, &luna)), None);
        });
        let at = above.then(|| {
            m.scroll(m.end() - 100.0);
            m.reading(INSIDE)
        });
        m.saw_latest = false;
        for (now, named) in steps {
            m.chat.fixture_update(|threads, _| {
                threads.screen_default(Some(MAIN), now, Some(&terra));
                if named.is_some() {
                    reply(threads, &older(None), 201..=250, Some(201));
                }
            });
            m.change(Change::Publish);
            let line = "holding to talk could send a screenshot to";
            let shown = m.words().iter().any(|words| words.contains(line));
            assert_eq!(shown, named.is_some());
            if let Some(name) = named {
                let node = m.word(&format!("{line} {name}."));
                for id in m.above(node) {
                    let region = m.props.get(&id).map(|p| p.accessibility.live_region);
                    assert_ne!(
                        region,
                        Some(LiveRegion::Polite),
                        "{name}'s line is announced"
                    );
                }
            }
            if let Some(at) = at {
                m.assert_at(at);
            } else {
                let y = m.physical_sample().offset.y.0;
                assert!((y - m.end()).abs() <= 1.0, "{named:?}: {y} of {}", m.end());
            }
            assert!(m.quiet(), "{named:?} moved the reader");
            assert!(!m.saw_latest, "{named:?} offered Latest");
        }
    }
}

#[test]
fn the_live_drawing_preamble_keeps_its_message_cursor_when_storage_takes_over() {
    use kumochi_protocol::message::{CallOutcome, SceneId, Tool, Work};
    use kumochi_shell_core::threads::chat::{Row, RowKey};

    const PREAMBLE: &str = "I'll draw a square.";
    const SAY: &str = "\n\nHere is the square.";
    let run = RunId(7);
    let mut m = Mounted::new(0);
    m.core.set_viewport(Size::new(Points(480.0), Points(480.0)));
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 1..=1, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        let text = |delta: &str| DataToShell::AssistantText {
            run,
            delta: delta.into(),
        };
        let work = |work| DataToShell::Work { run, work };
        for frame in [
            text(PREAMBLE),
            work(Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            }),
            text(SAY),
            work(Work::CallEnded {
                call: 0,
                outcome: CallOutcome::Done,
            }),
        ] {
            runs.apply_data(frame, 1);
        }
    });
    m.change(Change::Publish);
    m.key("ArrowUp");
    m.key("ArrowUp");
    assert_eq!(m.selected_message(), "Kumo: I'll draw a square.");

    m.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        runs.apply_data(DataToShell::RunEnd { run }, 1);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        let event = |id, kind, text: &str| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: Some(run),
            kind,
            text: text.into(),
            cut: false,
            written: false,
        };
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![
                    event(
                        6,
                        PageEventKind::ToolCall {
                            call: 0,
                            tool: Tool::Draw,
                            outcome: CallOutcome::Done,
                        },
                        "",
                    ),
                    event(5, PageEventKind::AssistantText, SAY),
                    event(4, PageEventKind::AssistantText, PREAMBLE),
                    event(3, PageEventKind::NoVisual { scene: SceneId(2) }, ""),
                ],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    m.chat.read(|_, rows, _| {
        let answers: Vec<_> = rows
            .rows()
            .iter()
            .filter_map(|(key, row)| matches!(row, Row::Kumo(_)).then_some((*key, *row)))
            .collect();
        assert_eq!(
            answers,
            [
                (RowKey::Event(EventId(4)), Row::Kumo(Answer::Stored)),
                (RowKey::Event(EventId(5)), Row::Kumo(Answer::Stored)),
            ],
            "stored rows took over instead of leaving the live answer in place"
        );
    });
    assert_eq!(m.selected_message(), "Kumo: I'll draw a square.");
}

/// The background turn as history stores it, from event `first`.
fn background_stored(run: RunId, first: u64, note: &str) -> Vec<PageEvent> {
    use kumochi_protocol::message::{CallOutcome, Tool};

    let event = |id, kind, text: &str| PageEvent {
        id: EventId(first + id),
        created_ms: 0,
        run: Some(run),
        kind,
        text: text.into(),
        cut: false,
        written: false,
    };
    let call = |call, outcome| PageEventKind::ToolCall {
        call,
        tool: Tool::Draw,
        outcome,
    };
    vec![
        event(4, PageEventKind::AssistantText, "Done."),
        event(3, call(1, CallOutcome::Done), ""),
        event(2, PageEventKind::Note, note),
        event(1, call(0, CallOutcome::Error), ""),
        event(0, PageEventKind::AssistantText, "Here's a soft background."),
    ]
}

/// The desk's background turn (renders/desk-2026-12-02, screenshot 2): an announcement, a draw the
/// shell refused, a repair note, a draw that worked, then the closing text.
#[test]
fn the_background_turn_keeps_its_work_in_one_collapsed_row_live_through_handoff_and_reopened() {
    use kumochi_protocol::message::{CallOutcome, Tool, Work};

    const NOTE: &str = "The shape was rejected; I'll add it first.";
    const LINE: &str = "2 tool calls · 1 ended in an error · 1 note";
    let run = RunId(7);
    let calls = ["Drawing: ended in an error", "Drawing: done"];
    let row_is = |m: &Mounted, open: bool| {
        let row = m.button(LINE).expect("one activity row");
        assert_eq!(m.props[&row].accessibility.state.expanded, Some(open));
        let words = m.words();
        assert_eq!(words.contains(&NOTE), open, "{words:?}");
        assert!(calls.iter().all(|call| words.contains(call) == open));
    };
    let stored = |first| background_stored(run, first, NOTE);

    let mut live = Mounted::new(0);
    live.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 997..=999, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        let text = |delta: &str| DataToShell::AssistantText {
            run,
            delta: delta.into(),
        };
        let work = |work| DataToShell::Work { run, work };
        for message in [
            text("Here's a soft background."),
            work(Work::CallStarted {
                call: 0,
                tool: Tool::Draw,
            }),
            work(Work::CallEnded {
                call: 0,
                outcome: CallOutcome::Error,
            }),
            work(Work::Note(NOTE.into())),
            work(Work::CallStarted {
                call: 1,
                tool: Tool::Draw,
            }),
            work(Work::CallEnded {
                call: 1,
                outcome: CallOutcome::Done,
            }),
            text("Done: it sits on a soft background."),
        ] {
            runs.apply_data(message, 1);
        }
    });
    live.change(Change::Publish);
    row_is(&live, false);
    live.press(LINE);
    row_is(&live, true);
    live.key("ArrowUp");
    assert_eq!(
        live.selected_message(),
        "Kumo: Done: it sits on a soft background."
    );
    live.chat.fixture_update(|threads, runs| {
        runs.apply_state(run, MAIN, Phase::Done, None);
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: stored(1_000),
                next: None,
            },
            1,
        );
    });
    live.change(Change::Publish);
    assert_eq!(live.selected_message(), "Kumo: Done.");
    row_is(&live, true);

    let mut reopened = Mounted::new(0);
    reopened.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: stored(10),
                next: None,
            },
            1,
        );
    });
    reopened.change(Change::Publish);
    row_is(&reopened, false);
    reopened.press(LINE);
    row_is(&reopened, true);
}

/// The desk's "3 drawing steps" row said its count again when opened; with nothing else to list,
/// it is a line, not a button.
#[test]
fn a_row_of_drawing_steps_alone_is_a_line_not_a_button() {
    const LINE: &str = "3 drawing steps";
    let run = RunId(7);
    let event = |id: u64, kind, text: &str| PageEvent {
        id: EventId(10 + id),
        created_ms: 0,
        run: Some(run),
        kind,
        text: text.into(),
        cut: false,
        written: false,
    };
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        let events = vec![
            event(4, PageEventKind::AssistantText, "Done."),
            event(3, PageEventKind::SceneStep, ""),
            event(2, PageEventKind::SceneStep, ""),
            event(1, PageEventKind::SceneStep, ""),
            event(0, PageEventKind::AssistantText, "Here's a sketch."),
        ];
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events,
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert!(m.button(LINE).is_none(), "{:?}", m.words());
    assert_eq!(
        m.words().iter().filter(|word| **word == LINE).count(),
        1,
        "{:?}",
        m.words()
    );
}

#[test]
fn a_turn_stopped_on_its_work_keeps_that_row_open_through_the_handoff() {
    use kumochi_protocol::message::{CallOutcome, Tool, Work};

    const LINE: &str = "1 tool call · 1 stopped";
    let run = RunId(7);
    let row_is_open = |m: &Mounted, stage: &str| {
        let row = m.button(LINE).expect("one activity row");
        assert_eq!(
            m.props[&row].accessibility.state.expanded,
            Some(true),
            "{stage}: {:?}",
            m.words()
        );
        assert!(m.words().contains(&"Drawing: stopped"), "{:?}", m.words());
    };
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, runs| {
        reply(threads, &older(None), 997..=999, None);
        runs.apply_state(run, MAIN, Phase::Answering, None);
        for message in [
            DataToShell::AssistantText {
                run,
                delta: "Starting.".into(),
            },
            DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            },
        ] {
            runs.apply_data(message, 1);
        }
        runs.apply_state(run, MAIN, Phase::Interrupted, None);
    });
    m.chat.fixture_ended(Answer::Stopped);
    m.change(Change::Publish);
    row_is_open(&m, "stopped");

    m.chat.fixture_update(|threads, _| {
        threads.settled(MAIN, run);
        threads.run_state(MAIN);
        let request = request(threads, &older(None));
        let event = |id, kind, text: &str| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: Some(run),
            kind,
            text: text.into(),
            cut: false,
            written: false,
        };
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![
                    event(
                        1_001,
                        PageEventKind::ToolCall {
                            call: 0,
                            tool: Tool::Draw,
                            outcome: CallOutcome::Stopped,
                        },
                        "",
                    ),
                    event(1_000, PageEventKind::AssistantText, "Starting."),
                ],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    row_is_open(&m, "handed off");
}

/// A long stored answer that shows little: one paragraph, then link definitions, which take a
/// full read of their own but draw nothing, so a second read of the answer stands out.
fn long_answer() -> String {
    use std::fmt::Write;
    let mut s = String::from("See **[the notes][r1]**\nfor every step.\n\n");
    for n in 1..=700 {
        writeln!(s, "[r{n}]: https://a.example/notes/{n} \"Note {n}\"")
            .expect("a String takes any write");
    }
    s
}

#[test]
fn a_settled_answer_reads_its_markdown_once_for_its_view_and_its_name() {
    use crate::platform::counting;
    let text = long_answer();
    let mut m = Mounted::new(0);
    std::hint::black_box(super::answer::read(&text));
    let made = counting::made();
    std::hint::black_box(super::answer::read(&text));
    let one_read = counting::made() - made;
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(1),
                    created_ms: 0,
                    run: Some(RunId(1)),
                    kind: PageEventKind::AssistantText,
                    text: text.clone(),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    });
    let made = counting::made();
    m.change(Change::Publish);
    let mounted = counting::made() - made;
    assert!(
        mounted < one_read * 3 / 2,
        "mounting took {mounted} allocations; one read takes {one_read}"
    );
    m.key("ArrowUp");
    assert_eq!(m.selected_message(), "Kumo: See the notes\nfor every step.");
}

const MINE: &str = "What changed in the release notes?";
const ANSWER: &str = "**Two** things.";
const ANSWER_NAME: &str = "Kumo: Two things.";
const COPY_MINE: &str = "Copy your message";
const COPY_ANSWER: &str = "Copy Kumo’s message";

/// Answers the list's first page with these stored events, oldest first.
fn page(threads: &mut Threads, events: &[(PageEventKind, &str)]) {
    let request = request(threads, &older(None));
    let mut page: Vec<PageEvent> = (1..)
        .zip(events)
        .map(|(id, (kind, text))| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: None,
            kind: kind.clone(),
            text: (*text).into(),
            cut: false,
            written: false,
        })
        .collect();
    page.reverse();
    threads.receive(
        DataToShell::Page {
            request,
            thread: MAIN,
            events: page,
            next: None,
        },
        1,
    );
}

/// A conversation of stored events, oldest first.
fn stored(events: &[(PageEventKind, &str)]) -> Mounted {
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, _| page(threads, events));
    m.change(Change::Publish);
    m
}

/// A chat whose page shows these stored events, oldest first, for a host mounted elsewhere.
pub(crate) fn stored_chat(events: &[(PageEventKind, &str)]) -> Chat {
    let chat = Chat::default();
    chat.fixture_update(open_main);
    chat.fixture_input(&Input::Enter);
    chat.fixture_update(|threads, _| page(threads, events));
    chat
}

pub(crate) fn not_accepted(cause: HistoryFailureCause) -> PageEventKind {
    PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause,
            delivery: DeliveryProof::NotAccepted,
        },
        screen: None,
    }
}

#[test]
fn copy_puts_the_words_as_written_on_the_clipboard_and_says_what_it_did_for_1_4_seconds() {
    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut m = stored(&[
        (PageEventKind::User, MINE),
        (PageEventKind::AssistantText, ANSWER),
    ]);
    let clipboard = Arc::new(MemoryClipboard::new(Some("keep this".into())));
    m.core
        .set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
    let access = |clipboard| {
        let mut declared = crate::platform::app::app_capabilities();
        declared.clipboard = clipboard;
        Arc::new(nsh_core::access::Access {
            declared,
            granted: None,
        })
    };
    m.core.set_access(access(true));
    let ticks = |m: &Mounted| {
        m.text
            .iter()
            .filter(|(id, t)| t.text == "✓" && m.core.measure(**id).is_some())
            .count()
    };
    assert_eq!(ticks(&m), 0);

    let mine = m.control(COPY_MINE).expect("Copy under my message");
    m.press_node(mine);
    assert_eq!(clipboard.text().as_deref(), Some(MINE));
    assert_eq!(m.control("Copied"), Some(mine));
    assert_eq!(ticks(&m), 1);
    clock.advance_to(clock.now() + Duration::from_millis(1399));
    m.settle();
    assert_eq!(m.control("Copied"), Some(mine), "still at 1.399 s");
    clock.advance_to(clock.now() + Duration::from_millis(1));
    m.settle();
    assert_eq!(m.control(COPY_MINE), Some(mine), "back to Copy at 1.4 s");
    assert_eq!(m.control("Copied"), None);
    assert_eq!(ticks(&m), 0);

    let answer = m.control(COPY_ANSWER).expect("Copy under Kumo's answer");
    m.press_node(answer);
    assert_eq!(
        clipboard.text().as_deref(),
        Some(ANSWER),
        "the answer's words as written, not as drawn"
    );
    assert_eq!(m.control("Copied"), Some(answer));
    clock.advance_to(clock.now() + Duration::from_millis(1400));
    m.settle();

    m.core.set_access(access(false));
    let mine = m.control(COPY_MINE).expect("Copy under my message");
    m.press_node(mine);
    assert_eq!(
        clipboard.text().as_deref(),
        Some(ANSWER),
        "a refused write leaves the clipboard as it was"
    );
    assert_eq!(m.control("Couldn't copy"), Some(mine));
    assert_eq!(m.control("Copied"), None);
    assert_eq!(ticks(&m), 0);
    clock.advance_to(clock.now() + Duration::from_millis(1400));
    m.settle();
    assert_eq!(m.control(COPY_MINE), Some(mine));
}

#[test]
fn copy_switches_from_the_link_ink_to_a_caption_even_under_the_pointer() {
    use kumochi_protocol::message::Look;

    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    for (look, [rest, hover, muted, green]) in [
        (
            Look::Day,
            [0x4F48_C9FF, 0x342C_A3FF, 0x5553_6BFF, 0x176B_41FF],
        ),
        (
            Look::Dusk,
            [0xB8B2_F7FF, 0xE1DF_FCFF, 0xB4B1_C9FF, 0x8FE3_B4FF],
        ),
    ] {
        let mut m = stored(&[(PageEventKind::User, MINE)]);
        m.core.set_environment(Environment {
            os: Os::Windows,
            reduce_motion: true,
            ..Environment::default()
        });
        m.core.set_appearance(crate::ui::theme::appearance(look));
        m.core
            .set_clipboard(Some(Arc::new(MemoryClipboard::new(None))));
        m.core.set_access(Arc::new(nsh_core::access::Access {
            declared: crate::platform::app::app_capabilities(),
            granted: None,
        }));
        m.settle();

        m.key("ArrowUp");
        let copy = m.control(COPY_MINE).expect("Copy is mounted");
        assert!(m.focus_stops().contains(&copy));
        let label = |m: &Mounted, word| {
            let mut path = Vec::new();
            let mut styles = m.text.iter().filter_map(|(&id, text)| {
                if text.text != word
                    || m.core.measure(id).is_none()
                    || m.styles.get(&id).is_some_and(|style| style.2)
                {
                    return None;
                }
                m.core.key_path(id, &mut path);
                path.contains(&copy).then(|| text.spans[0].style)
            });
            let style = styles.next().expect("a visible label on the button");
            assert!(styles.next().is_none(), "only one visible label");
            style
        };
        assert_eq!(label(&m, "Copy").color.0, rest);
        m.core.set_states(copy, state::HOVERED);
        m.settle();
        let link = label(&m, "Copy");
        assert_eq!((link.color.0, link.font_size), (hover, Points(14.0)));
        assert!(link.decoration.underline);
        let hit = m.core.measure(copy).unwrap().frame.size;
        assert_eq!(hit.height, Points(28.0));

        m.press_node(copy);
        assert_eq!(m.control("Copied"), Some(copy));
        assert!(m.focus_stops().contains(&copy));
        let copied_hit = m.core.measure(copy).unwrap().frame.size;
        assert_eq!(copied_hit.height, hit.height);
        assert!(copied_hit.width >= hit.width);
        let caption = label(&m, "Copied");
        assert_eq!((caption.color.0, caption.font_size), (muted, Points(12.0)));
        assert_eq!(
            (caption.font_weight, caption.line_height),
            (400, Points(16.0))
        );
        assert!(caption.decoration.is_none());
        let tick = m
            .text
            .iter()
            .find(|(id, text)| text.text == "✓" && m.core.measure(**id).is_some())
            .expect("a green tick beside the caption")
            .1;
        assert_eq!(tick.spans[0].style.color.0, green);
    }
}

#[test]
fn copy_shows_under_the_pointer_or_the_message_cursor_and_the_keyboard_reaches_it_from_there() {
    let mut m = stored(&[
        (PageEventKind::User, MINE),
        (PageEventKind::AssistantText, ANSWER),
    ]);
    let shown = |m: &Mounted, name: &str| {
        let (opacity, pointer, _) = m.copy_row(m.control(name).expect("Copy is mounted"));
        (opacity, pointer)
    };
    let hidden = (0.0, PointerEvents::None);
    let visible = (1.0, PointerEvents::Auto);
    let group = m.copy_row(m.control(COPY_MINE).expect("Copy is mounted")).2;
    assert_eq!(shown(&m, COPY_MINE), hidden, "faded out and untouchable");
    assert_eq!(shown(&m, COPY_ANSWER), hidden);
    assert_eq!(m.focus_stops(), [m.list()], "Copy is no Tab stop at rest");

    m.core.set_states(group, state::HOVERED);
    m.settle();
    assert_eq!(shown(&m, COPY_MINE), visible, "under the pointer");
    assert_eq!(
        shown(&m, COPY_ANSWER),
        hidden,
        "only under the hovered message"
    );
    m.core.set_states(group, 0);
    m.settle();
    assert_eq!(shown(&m, COPY_MINE), hidden);

    m.key("ArrowUp");
    assert_eq!(m.selected_message(), ANSWER_NAME);
    assert_eq!(shown(&m, COPY_ANSWER), visible, "with the message cursor");
    assert_eq!(shown(&m, COPY_MINE), hidden);
    let copies: Vec<&str> = m
        .focus_stops()
        .into_iter()
        .filter_map(|id| m.props[&id].accessibility.label.as_deref())
        .filter(|name| name.starts_with("Copy"))
        .collect();
    assert_eq!(
        copies,
        [COPY_ANSWER],
        "Tab from the list reaches the cursor's Copy alone"
    );
    assert!(m.focus_stops().contains(&m.list()));
}

#[test]
fn a_writing_answer_has_no_copy() {
    let mut m = stored(&[(PageEventKind::User, MINE)]);
    let run = RunId(7);
    m.chat.fixture_update(|_, runs| {
        runs.apply_state(run, MAIN, Phase::Answering, None);
        runs.apply_data(
            DataToShell::AssistantText {
                run,
                delta: "Half an answer".into(),
            },
            1,
        );
    });
    m.change(Change::Publish);
    assert!(m.words().contains(&"Half an answer\u{fffc}"));
    let copies: Vec<&str> = m
        .props
        .iter()
        .filter(|(id, _)| m.core.measure(**id).is_some())
        .filter_map(|(_, p)| p.accessibility.label.as_deref())
        .filter(|name| name.starts_with("Copy"))
        .collect();
    assert_eq!(copies, [COPY_MINE]);
}

#[test]
fn a_failed_message_says_its_recorded_cause_and_offers_only_that_causes_fix() {
    for (cause, sentence, fix) in [
        (
            HistoryFailureCause::ChatGptSignIn,
            "I’ve been signed out of ChatGPT.",
            Some("Sign in again"),
        ),
        (
            HistoryFailureCause::AnthropicKeyRejected,
            "Anthropic turned my key down.",
            Some("Open Connections"),
        ),
        (
            HistoryFailureCause::AnthropicCredit,
            "You're out of API credit. Check Billing in the Claude Console.",
            None,
        ),
        (
            HistoryFailureCause::AnthropicSpendLimit,
            "You've reached your Anthropic spending limit. Check Spend limits in the Claude Console.",
            None,
        ),
        (
            HistoryFailureCause::ChatGptUnsupported,
            "ChatGPT doesn't support this kind of request in Kumochi. Try another model.",
            Some("Pick another model"),
        ),
        (
            HistoryFailureCause::ClaudeCodeAuth,
            "Claude Code couldn't use your sign-in. Check Connections.",
            Some("Open Connections"),
        ),
        (
            HistoryFailureCause::ClaudeCodeBilling,
            "Claude Code couldn't bill your account. Check your billing in Claude.",
            None,
        ),
        (
            HistoryFailureCause::AnthropicRetention,
            "Anthropic runs this model only when 30-day data retention is on, and it's off for this key. Pick another model.",
            Some("Pick another model"),
        ),
        (
            HistoryFailureCause::ClaudeCodeSignedOut,
            "I’ve been signed out of Claude Code.",
            Some("Sign in again"),
        ),
    ] {
        let mut m = stored(&[(not_accepted(cause), MINE)]);
        let mut expected = vec!["Copy", "Jan 1, 1970", MINE, "Not delivered", sentence];
        expected.extend(fix);
        expected.sort_unstable();
        assert_eq!(m.words(), expected, "{cause:?}");
        if fix == Some("Pick another model") {
            m.press("Pick another model");
            assert!(matches!(m.sent(), Ok(Input::PickModel)));
            assert!(m.quiet());
            assert_eq!(m.connections.get(), 0, "Settings stays shut");
        } else if let Some(fix) = fix {
            m.press(fix);
            assert_eq!(m.connections.get(), 1, "{fix} opens Settings › Connections");
            assert!(m.quiet(), "{fix} asks the core for nothing");
        }
    }
    let unproven = PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause: HistoryFailureCause::LiveBudgetSpent,
            delivery: DeliveryProof::Unproven,
        },
        screen: None,
    };
    let m = stored(&[(unproven, MINE)]);
    let mut expected = vec![
        "Ask again",
        "Copy",
        "Jan 1, 1970",
        "Something went wrong. Kumo may already have started on this.",
        "I ran out of model requests for this run.",
        MINE,
    ];
    expected.sort_unstable();
    assert_eq!(m.words(), expected, "a spent budget keeps its cause");
    let m = stored(&[(PageEventKind::FailedUser, MINE)]);
    assert_eq!(
        m.words(),
        [
            "Ask again",
            "Copy",
            "Jan 1, 1970",
            "Something went wrong. Kumo may already have started on this.",
            MINE
        ],
        "no cause recorded: the delivery line has no move but the repeat"
    );
}

#[test]
fn a_kept_message_claude_code_refused_says_why_and_opens_connections() {
    use crate::platform::shell::Shell;
    use kumochi_protocol::message::{Action, ErrorKey, Incarnation, UserError};
    use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};

    let run = RunId(7);
    let mut shell = Shell::new(LinkHandle::detached());
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.chat.fixture_update(|threads, runs| {
        runs.settings(MAIN);
        threads.show_for(Some(MAIN));
    });
    let reason = UserError::new(
        ErrorKey::ClaudeCodeUnavailable,
        vec![],
        vec![Action::OpenSettings],
    );
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run,
        thread: MAIN,
        phase: Phase::Failed,
        error: Some(reason.expect("one action")),
        origin: None,
    });
    shell.chat.fixture_input(&Input::Enter);
    shell.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![PageEvent {
                    id: EventId(1),
                    created_ms: 0,
                    run: Some(run),
                    kind: PageEventKind::ConnectionFailed {
                        failure: HistoryFailure {
                            cause: HistoryFailureCause::Refused,
                            delivery: DeliveryProof::NotSent,
                        },
                        screen: None,
                    },
                    text: MINE.into(),
                    cut: false,
                    written: false,
                }],
                next: None,
            },
            1,
        );
    });
    let mut m = Mounted::from_chat::<false>(shell.chat.clone());
    let mut expected = [
        "Copy",
        "Jan 1, 1970",
        MINE,
        "Not sent",
        "Try again",
        "Claude Code is unavailable. Restart Kumochi before trying again.",
        "Open Connections",
    ];
    expected.sort_unstable();
    assert_eq!(m.words(), expected);
    m.press("Open Connections");
    assert_eq!(m.connections.get(), 1);
    assert!(m.quiet(), "Open Connections asks the core for nothing");
}

#[test]
fn a_temporary_refusal_offers_try_again() {
    let m = stored(&[(
        not_accepted(HistoryFailureCause::AnthropicRateLimited),
        MINE,
    )]);
    let words = m.words();
    assert!(words.contains(&"Not delivered"));
    assert!(words.contains(&"Try again"));
    assert!(!words.contains(&"Ask again"));
}

#[test]
fn a_turn_the_plan_limit_failed_shows_the_plan_card_whose_pick_asks_for_the_boxs_picker() {
    let mut m = stored(&[(not_accepted(HistoryFailureCause::ChatGptUsageLimit), MINE)]);
    let words = m.words();
    for line in [
        "Your ChatGPT plan is used up for now.",
        "Your ChatGPT plan is used up for now",
        "Wait for it to reset, or pick a model from another connection.",
        "Manage usage",
        "Pick another model",
    ] {
        assert!(words.contains(&line), "{line}");
    }
    m.focused.clear();
    m.press("Pick another model");
    assert!(matches!(m.sent(), Ok(Input::PickModel)));
    assert!(m.quiet());
    assert_eq!(m.connections.get(), 0, "Settings stays shut");
    let field = m.props.iter().find_map(|(&id, p)| {
        (p.accessibility.label.as_deref() == Some("Message box")).then_some(id)
    });
    assert_eq!(
        m.focused,
        [field.expect("the message box is mounted")],
        "the focus leaves a card that may go"
    );
    let m = stored(&[
        (
            not_accepted(HistoryFailureCause::ChatGptUsageLimit),
            "Older",
        ),
        (PageEventKind::User, MINE),
    ]);
    assert!(
        !m.words().contains(&"Pick another model"),
        "a later turn takes the card away"
    );
}

#[test]
fn pick_another_model_is_disabled_while_the_boxs_chip_is() {
    for cause in [
        HistoryFailureCause::ChatGptUsageLimit,
        HistoryFailureCause::AnthropicRetention,
    ] {
        let mut m = stored(&[(not_accepted(cause), MINE)]);
        m.focused.clear();
        let link = m.button("Pick another model").expect("the link shows");
        for picks in [false, true] {
            m.change(Change::Picks(picks));
            assert!(m.words().contains(&"Pick another model"), "the link stays");
            let disabled = m.props[&link].accessibility.state.disabled;
            assert_eq!(disabled, !picks, "{cause:?}");
        }
        assert!(m.focused.is_empty(), "{cause:?}: the focus was elsewhere");
        m.core.set_states(link, state::FOCUSED);
        m.settle();
        m.change(Change::Picks(false));
        let field = m.control_labelled("Message box");
        assert_eq!(m.focused, [field], "{cause:?}: the box takes the focus");
        m.change(Change::Picks(true));
        assert_eq!(m.focused, [field], "{cause:?}: and keeps it");
    }
}

#[test]
fn manage_usage_opens_one_tab_until_its_open_answers() {
    let mut m = stored(&[(not_accepted(HistoryFailureCause::ChatGptUsageLimit), MINE)]);
    m.core.set_access(Arc::new(nsh_core::access::Access {
        declared: crate::platform::app::app_capabilities(),
        granted: None,
    }));
    let opens = |m: &mut Mounted| {
        let mut opens = Vec::new();
        m.core.take_url_opens(&mut opens);
        opens
    };
    m.press("Manage usage");
    m.press("Manage usage");
    let first = opens(&mut m);
    assert_eq!(
        first
            .iter()
            .map(|(_, url)| url.as_str())
            .collect::<Vec<_>>(),
        [kumochi_protocol::message::MANAGE_USAGE_URL],
        "a second press while the first is opening opens nothing"
    );
    m.core.answer_open_url(first[0].0, false);
    m.settle();
    assert!(m.words().contains(&"Couldn't open the link."));
    m.press("Manage usage");
    assert_eq!(
        opens(&mut m).len(),
        1,
        "an answered open lets the next press through"
    );
}

#[test]
fn with_nothing_connected_the_card_asks_for_a_model_and_opens_connections() {
    let mut m = stored(&[(PageEventKind::User, MINE)]);
    assert!(!m.words().contains(&"I need a model to think with"));
    m.chat.set_connected(Connected::Nothing);
    m.change(Change::Publish);
    let words = m.words();
    assert!(words.contains(&"I need a model to think with"));
    assert!(words.contains(
        &"Connect a plan or a key, or set up a model on this computer in Settings → Models."
    ));
    m.press("Open Connections");
    assert_eq!(m.connections.get(), 1);
    assert!(m.quiet(), "Open Connections asks the core for nothing");
    m.chat.set_connected(Connected::Something);
    m.change(Change::Publish);
    assert!(!m.words().contains(&"I need a model to think with"));
}

fn not_sent(screen: Option<HeldScreen>) -> PageEventKind {
    PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause: HistoryFailureCause::AnthropicCredit,
            delivery: DeliveryProof::NotSent,
        },
        screen,
    }
}

/// A message the next one replaced before it was sent says so as the refused one below it does,
/// with no cause: the reader sees which words never left.
#[test]
fn a_replaced_and_a_refused_message_both_read_not_sent_and_only_the_newest_tries_again() {
    let never = |cause| PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause,
            delivery: DeliveryProof::NotSent,
        },
        screen: None,
    };
    let m = stored(&[
        (never(HistoryFailureCause::Replaced), "Older"),
        (never(HistoryFailureCause::Refused), MINE),
    ]);
    let mut expected = vec![
        "Copy",
        "Copy",
        "Jan 1, 1970",
        "Not sent",
        "Not sent",
        "Older",
        "Try again",
        MINE,
    ];
    expected.sort_unstable();
    assert_eq!(m.words(), expected);
}

/// A message stopped before it was sent says so with no cause, and tries again.
#[test]
fn a_message_stopped_before_it_was_sent_reads_not_sent_and_tries_again() {
    let stopped = PageEventKind::ConnectionFailed {
        failure: HistoryFailure {
            cause: HistoryFailureCause::Stopped,
            delivery: DeliveryProof::NotSent,
        },
        screen: None,
    };
    let m = stored(&[(stopped, MINE)]);
    let mut expected = vec!["Copy", "Jan 1, 1970", "Not sent", "Try again", MINE];
    expected.sort_unstable();
    assert_eq!(m.words(), expected);
}

/// A message whose provider couldn't be reached says so and that nothing went, beside Try again,
/// which says when it leaves the image out. Mutation: give one of these causes no line.
#[test]
fn a_message_whose_provider_was_unreachable_reads_not_sent_and_names_it() {
    for (cause, says) in [
        (
            HistoryFailureCause::ChatGptUnreachable,
            "I couldn’t reach ChatGPT.",
        ),
        (
            HistoryFailureCause::AnthropicUnreachable,
            "I couldn’t reach Anthropic.",
        ),
    ] {
        for (screen, repeat) in [
            (None, "Try again"),
            (Some(HeldScreen::Unsent), "Try again without images"),
        ] {
            let failure = HistoryFailure {
                cause,
                delivery: DeliveryProof::NotSent,
            };
            let m = stored(&[(PageEventKind::ConnectionFailed { failure, screen }, MINE)]);
            let mut expected = vec!["Copy", "Jan 1, 1970", "Not sent", repeat, MINE, says];
            expected.sort_unstable();
            assert_eq!(m.words(), expected, "{cause:?} {screen:?}");
        }
    }
}

/// A message the model on this computer never got says why in the error's own words, beside Try again,
/// and keeps its own. Mutation: give one of these causes no line.
#[test]
fn a_message_the_local_model_never_got_says_why() {
    use HistoryFailureCause as Cause;
    use kumochi_protocol::message::ErrorKey;

    for (cause, key) in [
        (Cause::LocalNotAnswering, ErrorKey::LocalNotAnswering),
        (Cause::LocalModelGone, ErrorKey::LocalModelGone),
        (Cause::LocalTooLong, ErrorKey::LocalTooLong),
        (Cause::LocalRemote, ErrorKey::LocalRemote),
        (Cause::LocalOllamaOld, ErrorKey::LocalOllamaOld),
        (Cause::LocalMoved, ErrorKey::LocalMoved),
    ] {
        let failed = PageEventKind::ConnectionFailed {
            failure: HistoryFailure {
                cause,
                delivery: DeliveryProof::NotSent,
            },
            screen: None,
        };
        let says = crate::words::catalog().error(&key.into());
        let m = stored(&[(failed, MINE)]);
        let mut expected = vec!["Copy", "Jan 1, 1970", "Not sent", "Try again", MINE, &says];
        expected.sort_unstable();
        assert_eq!(m.words(), expected, "{cause:?}");
        if cause == Cause::LocalNotAnswering {
            let start_it =
                "The model server on this computer isn’t answering. Start it, then try again.";
            assert_eq!(says, start_it);
        }
    }
}

#[test]
fn the_newest_failed_message_offers_its_repeat_named_for_its_words() {
    use kumochi_protocol::message::RepeatHow;

    for (kind, label, how) in [
        (not_sent(None), "Try again", RepeatHow::TryAgain),
        (
            not_sent(Some(HeldScreen::NotIncluded(ScreenClass::Changed))),
            "Try again",
            RepeatHow::TryAgain,
        ),
        (
            not_sent(Some(HeldScreen::NotIncluded(ScreenClass::ModelCantSee))),
            "Try again",
            RepeatHow::TryAgain,
        ),
        (
            not_sent(Some(HeldScreen::Unsent)),
            "Try again without images",
            RepeatHow::TryAgain,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Withdrawn,
            },
            "Ask again",
            RepeatHow::AskAgain,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Unsent,
            },
            "Ask again",
            RepeatHow::AskAgain,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Image,
            },
            "Ask again without images",
            RepeatHow::AskAgain,
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::Screen,
            },
            "Ask again",
            RepeatHow::AskAgain,
        ),
    ] {
        let mut m = stored(&[(not_sent(None), "Older"), (kind, MINE)]);
        let button = m.control(&format!("{label}: {MINE}")).expect(label);
        assert!(!m.props[&button].accessibility.state.disabled, "{label}");
        assert_eq!(m.control("Try again: Older"), None, "only the newest");
        m.press(label);
        let pressed = m.sent().expect("the press asks the core");
        assert!(
            matches!(pressed, Input::Repeat(EventId(2), asked, None) if asked == how),
            "{label}"
        );
        assert!(m.quiet());
    }
}

#[test]
fn a_pressed_repeat_reads_sending_disabled_and_a_refusal_shows_its_reason_beside_it() {
    use kumochi_protocol::message::RepeatHow;
    use kumochi_shell_core::presence::typing::Admission;

    let mut m = stored(&[(PageEventKind::FailedUser, MINE)]);
    m.chat.fixture_update(|_, runs| {
        assert!(runs.ask_repeat(EventId(1), RepeatHow::AskAgain));
    });
    m.change(Change::Publish);
    let sending = m
        .control(&format!("Sending…: {MINE}"))
        .expect("the press shows at once");
    assert!(m.props[&sending].accessibility.state.disabled);
    assert_eq!(m.control(&format!("Ask again: {MINE}")), None);
    m.chat.fixture_update(|_, runs| {
        runs.decide_repeat(Admission::Proceed, |_| None, None, |_| panic!("refused"));
    });
    m.change(Change::Publish);
    let again = m
        .control(&format!("Ask again: {MINE}"))
        .expect("pressable again");
    assert!(!m.props[&again].accessibility.state.disabled);
    assert!(m.words().contains(&"This one can't be sent again."));
    assert!(m.words().contains(&MINE), "the message itself is unchanged");
}

/// The line under a turn that fell back says why, and which model answered. Mutation: show the
/// event's own text, which is empty.
#[test]
fn a_turn_that_fell_back_shows_why_and_who_answered() {
    use kumochi_protocol::message::{ConnectionKind, FallbackReason, ModelName};

    let line = PageEventKind::FellBack {
        why: FallbackReason::PlanUsedUp,
        from: ConnectionKind::ChatGpt,
        model: ModelName::new("Qwen3 8B").expect("name"),
        without_screen: false,
    };
    let m = stored(&[
        (PageEventKind::User, MINE),
        (line, ""),
        (PageEventKind::AssistantText, "Hello"),
    ]);
    assert!(m.words().contains(
        &"Your ChatGPT plan is used up for now. I moved this one to Qwen3 8B on this computer."
    ));
}

const SLOW_LINE: &str = "The model on this computer hasn't started answering yet. This can take \
                         several minutes.";

/// Publishes, and adds each text the slow turn's line was given to `said`.
fn publish_hearing(m: &mut Mounted, said: &mut Vec<NodeId>) {
    m.changes.try_send(Change::Publish).expect("mounted");
    m.flush_with_mounts(Frames::Advance, |item| {
        if let MountItem::Text { id, text, .. } = item
            && text.text == SLOW_LINE
        {
            said.push(*id);
        }
    });
}

/// The line for a slow turn on the model on this computer changes a text that was mounted before
/// it, once, so a screen reader hears it once. A reader at the end stays there as it comes and
/// goes, and one above it isn't moved. Mutations: mount the line as it comes; follow a reader who
/// scrolled up.
#[test]
fn a_slow_turns_line_is_heard_once_and_moves_no_one() {
    for above in [false, true] {
        let mut m = Mounted::new(1);
        let at = above.then(|| {
            m.scroll(m.end() - 120.0);
            m.reading(INSIDE)
        });
        let mounted: Vec<_> = m.text.keys().copied().collect();
        let end = m.end();
        let mut said = Vec::new();
        for _ in 0..2 {
            m.chat.fixture_slow(MAIN, RunId(7));
            publish_hearing(&mut m, &mut said);
        }
        let [line] = said[..] else {
            panic!("said once: {said:?}");
        };
        assert!(mounted.contains(&line), "mounted before it was said");
        assert!(m.above(line).iter().any(|id| {
            m.props
                .get(id)
                .is_some_and(|p| p.accessibility.live_region == LiveRegion::Polite)
        }));
        assert!(m.end() > end, "the line takes its own room");
        let check = |m: &Mounted| match at {
            Some(at) => m.assert_at(at),
            None => assert_eq!(m.physical_sample().offset.y.0, m.end(), "at the end"),
        };
        check(&m);
        m.chat.fixture_ended(Answer::Stopped);
        m.change(Change::Publish);
        assert!(!m.words().contains(&SLOW_LINE));
        check(&m);
        if above {
            m.key("End");
            apply_reader_inputs(&mut m);
            m.settle();
        }
        assert_eq!(m.end(), end, "its room goes with a reader at the end");
        assert_eq!(m.physical_sample().offset.y.0, end);
    }
}

/// A reader who stops just above the end while the line shows isn't moved when it goes, though its
/// room was what they stood on. Where Latest lies over the list's end, the line stands above it.
/// Mutations: fold the room away under them; count on Copy's height under the line.
#[test]
fn a_reader_paused_inside_a_slow_turns_line_stays_as_it_goes() {
    for short in [false, true] {
        SHORT.set(short);
        let mut m = Mounted::new(1);
        m.chat.fixture_slow(MAIN, RunId(7));
        m.change(Change::Publish);
        let near = m.end() - 2.0;
        m.scroll(near);
        m.reading(INSIDE);
        m.settle();
        if short {
            let place = |id| m.core.measure(id).expect("laid out");
            let latest = place(m.button("Latest ↓").expect("Latest shows")).page.y.0;
            let list = place(m.list());
            assert!(latest < list.page.y.0 + list.frame.size.height.0);
            let line = m.text.iter().find(|(_, text)| text.text == SLOW_LINE);
            let line = place(*line.expect("the line's text").0);
            assert!(line.page.y.0 + line.frame.size.height.0 <= latest);
        }
        let at = m.position();
        m.chat.fixture_ended(Answer::Stopped);
        m.change(Change::Publish);
        assert!(!m.words().contains(&SLOW_LINE));
        assert_eq!(m.position(), at);
        assert!((m.physical_sample().offset.y.0 - near).abs() <= 0.5);
        assert!(near <= m.end(), "nothing pulls them back");
    }
}

/// Older pages that push the slow turn out and the way back to it say nothing again, and the line
/// takes no room under another page's end. Mutations: empty the text while the turn is out; keep a
/// paused reader's room there.
#[test]
fn a_slow_turns_line_is_not_heard_again_after_older_pages() {
    let mut m = Mounted::new(4);
    let mut said = Vec::new();
    m.chat.fixture_slow(MAIN, RunId(7));
    publish_hearing(&mut m, &mut said);
    assert_eq!(said.len(), 1);
    m.key("PageUp");
    apply_reader_inputs(&mut m);
    m.chat.fixture_update(|threads, _| {
        threads.older_events();
        reply(threads, &older(Some(51)), 50..=50, None);
    });
    m.chat.fixture_slow(MAIN, RunId(7));
    publish_hearing(&mut m, &mut said);
    assert_eq!(m.window(), (50, 249));
    assert_eq!(m.slow_line_room(), 0.0);
    for _ in 0..4 {
        m.key("PageDown");
        apply_reader_inputs(&mut m);
    }
    m.chat
        .fixture_update(|threads, _| reply(threads, &newer_page(249), 250..=250, None));
    m.chat.fixture_slow(MAIN, RunId(7));
    publish_hearing(&mut m, &mut said);
    assert_eq!(m.window(), (51, 250));
    m.key("End");
    apply_reader_inputs(&mut m);
    publish_hearing(&mut m, &mut said);
    assert_eq!(said.len(), 1, "heard once: {said:?}");
    assert!(m.words().contains(&SLOW_LINE));
    assert!(m.slow_line_room() > 0.0);
}

/// A held-back repeat's row shows its line and stays pressable, and the press says which model that
/// line named; a message that was never the local model's shows none.
#[test]
fn a_repeat_pressed_under_its_line_names_the_model_it_showed() {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, RepeatHow, ScreenRecipient};

    let line = "You wrote this for the model on this computer. Press Ask again to send it to Luna.";
    let to = ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("luna").expect("valid"),
    };
    for local in [true, false] {
        let kind = if local {
            PageEventKind::FailedLocal { failure: None }
        } else {
            PageEventKind::FailedUser
        };
        let mut m = stored(&[(kind, MINE)]);
        assert!(!m.words().contains(&line));
        m.press("Ask again");
        let first = m.sent().expect("the press asks the core");
        assert!(matches!(
            first,
            Input::Repeat(EventId(1), RepeatHow::AskAgain, None)
        ));
        m.chat.fixture_repeat_line(EventId(1), to.clone(), "Luna");
        m.change(Change::Publish);
        assert_eq!(m.words().contains(&line), local);
        m.press("Ask again");
        let second = m.sent().expect("the press asks the core");
        let named = local.then(|| to.clone());
        assert!(matches!(second, Input::Repeat(EventId(1), _, under) if under == named));
    }
}

#[test]
fn a_repeat_press_hands_the_focus_to_the_message_box() {
    let mut m = stored(&[(not_sent(None), MINE)]);
    m.focused.clear();
    m.press("Try again");
    assert!(m.sent().is_ok(), "the press asks the core");
    let field = m.props.iter().find_map(|(&id, p)| {
        (p.accessibility.label.as_deref() == Some("Message box")).then_some(id)
    });
    assert_eq!(m.focused, [field.expect("the message box is mounted")]);
}

#[test]
fn a_refusal_shows_its_reason_on_a_message_that_no_longer_offers_the_repeat() {
    use kumochi_protocol::message::RepeatHow;
    use kumochi_shell_core::presence::typing::Admission;

    let mut m = stored(&[
        (PageEventKind::FailedUser, "Older"),
        (PageEventKind::FailedUser, MINE),
    ]);
    m.chat.fixture_update(|_, runs| {
        assert!(runs.ask_repeat(EventId(1), RepeatHow::AskAgain));
        runs.decide_repeat(Admission::Proceed, |_| None, None, |_| panic!("refused"));
    });
    m.change(Change::Publish);
    assert_eq!(
        m.control("Ask again: Older"),
        None,
        "only the newest offers"
    );
    assert!(m.words().contains(&"This one can't be sent again."));
}

#[test]
fn a_repeated_message_keeps_its_line_says_it_was_asked_again_below_and_offers_nothing() {
    use kumochi_protocol::message::RepeatHow;

    for how in [RepeatHow::TryAgain, RepeatHow::AskAgain] {
        let m = stored(&[
            (
                PageEventKind::Repeated {
                    how,
                    failure: None,
                    screen: None,
                },
                MINE,
            ),
            (PageEventKind::User, "Repeat"),
        ]);
        assert_eq!(
            m.words(),
            [
                "Asked again below",
                "Copy",
                "Copy",
                "Jan 1, 1970",
                "Repeat",
                "Something went wrong. Kumo may already have started on this.",
                MINE
            ],
            "{how:?}"
        );
    }
}

const SCREEN_SENT: &str = "A screenshot of your screen may have been sent with this message. Kumochi does not save the image in chat history.";

const WINDOW_SENT: &str = "A screenshot of the window under your pointer may have been sent with this message. Kumochi does not save the image in chat history.";

const IMAGE_SENT: &str = "What you attached to this message may have been sent. Kumochi does not save images in chat history.";

/// Each mounted screen mark, named by its note, with the opacity it shows at through its
/// ancestors and whether they all take the pointer.
fn screen_marks(m: &Mounted) -> Vec<(NodeId, f32, bool)> {
    marks_named(m, SCREEN_SENT)
}

/// [`screen_marks`], for the mark whose note is `note`.
fn marks_named(m: &Mounted, note: &str) -> Vec<(NodeId, f32, bool)> {
    let mut marks: Vec<_> = m
        .props
        .iter()
        .filter(|(id, p)| {
            p.accessibility.role == AccessibilityRole::Image
                && p.accessibility.label.as_deref() == Some(note)
                && m.core.measure(**id).is_some()
        })
        .map(|(&id, _)| {
            let (mut opacity, mut pointer, mut at) = (1.0, true, Some(id));
            while let Some(node) = at {
                opacity *= m.styles.get(&node).map_or(1.0, |s| s.0);
                pointer &= m
                    .props
                    .get(&node)
                    .is_none_or(|p| p.pointer_events != PointerEvents::None);
                at = m.parents.get(&node).copied();
            }
            (id, opacity, pointer)
        })
        .collect();
    marks.sort_unstable_by_key(|(id, ..)| *id);
    marks
}

/// History restores a picture that may have left, so the mark's note and name say "may have been
/// sent", in the words the turn's kind has. Mutation: say it was sent.
#[test]
fn a_message_whose_screenshot_left_has_a_mark_always_shown_and_named_by_its_note() {
    for (screen, note) in [
        (HeldScreen::Screen, SCREEN_SENT),
        (HeldScreen::Attached, WINDOW_SENT),
    ] {
        let mut m = stored(&[
            (PageEventKind::HeldTurn { screen }, MINE),
            (PageEventKind::AssistantText, ANSWER),
        ]);
        assert_eq!(
            marks_named(&m, note)
                .iter()
                .map(|&(_, o, p)| (o, p))
                .collect::<Vec<_>>(),
            [(1.0, true)],
            "{screen:?}: one mark, shown at rest and pointable for its note"
        );
        assert_eq!(
            marks_named(&m, IMAGE_SENT),
            [],
            "it names no attached image"
        );
        assert_eq!(m.focus_stops(), [m.list()], "no Tab stop at rest");

        m.key("ArrowUp");
        m.key("ArrowUp");
        assert_eq!(m.selected_message(), format!("You: {MINE}"));
        let mut stops: Vec<&str> = m
            .focus_stops()
            .into_iter()
            .filter_map(|id| m.props[&id].accessibility.label.as_deref())
            .collect();
        stops.sort_unstable();
        assert_eq!(
            stops,
            [note, "Conversation with Kumo", COPY_MINE],
            "Tab from the list reaches the cursor's Copy and mark"
        );
        assert_eq!(
            marks_named(&m, note)[0].1,
            1.0,
            "the cursor doesn't fade it"
        );
    }
}

/// An attached image's mark carries its own note, never a screenshot's, on a sent message and on
/// one that failed after the image may have gone. The keyboard opens the note, whose shown copy a
/// screen reader doesn't read again. Mutations: mark an image as a screenshot; leave an image
/// unmarked; leave the shown copy in the accessibility tree.
#[test]
fn a_message_whose_attached_image_may_have_left_has_its_own_mark() {
    for kind in [
        PageEventKind::HeldTurn {
            screen: HeldScreen::Image,
        },
        PageEventKind::FailedHeldTurn {
            screen: HeldScreen::Image,
        },
    ] {
        let mut m = stored(&[(kind, MINE)]);
        assert_eq!(
            marks_named(&m, IMAGE_SENT)
                .iter()
                .map(|&(_, o, p)| (o, p))
                .collect::<Vec<_>>(),
            [(1.0, true)],
            "one mark, shown at rest and pointable for its note"
        );
        assert_eq!(screen_marks(&m), [], "it names no screenshot");
        let mark = marks_named(&m, IMAGE_SENT)[0].0;
        assert!(!m.focus_stops().contains(&mark), "no Tab stop at rest");

        m.key("ArrowUp");
        assert_eq!(m.selected_message(), format!("You: {MINE}"));
        let mark = marks_named(&m, IMAGE_SENT)[0].0;
        assert!(
            m.focus_stops().contains(&mark),
            "Tab from the list reaches the cursor's mark"
        );

        assert!(
            !m.words().contains(&IMAGE_SENT),
            "the note waits for the focus"
        );
        m.core.set_input_modality(InputModality::Keyboard);
        m.core.set_states(mark, state::FOCUSED);
        m.settle();
        let shown = m.above(m.word(IMAGE_SENT));
        assert!(
            (shown.iter()).any(|node| m.props.get(node).is_some_and(|p| p.accessibility.hidden)),
            "the mark's name already says it"
        );
    }
}

#[test]
fn no_mark_where_no_screenshot_left() {
    let failure = HistoryFailure {
        cause: HistoryFailureCause::AnthropicCredit,
        delivery: DeliveryProof::NotSent,
    };
    let m = stored(&[
        (PageEventKind::User, "Typed"),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::NotIncluded(ScreenClass::CantShare),
            },
            "Not included",
        ),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::Withdrawn,
            },
            "Withdrawn",
        ),
        (
            PageEventKind::HeldTurn {
                screen: HeldScreen::Unsent,
            },
            "Unsent",
        ),
        (
            PageEventKind::FailedHeldTurn {
                screen: HeldScreen::NotIncluded(ScreenClass::NotReady),
            },
            "Failed before",
        ),
        (
            PageEventKind::ConnectionFailed {
                failure,
                screen: None,
            },
            "Not sent",
        ),
    ]);
    assert_eq!(screen_marks(&m), []);
    assert_eq!(marks_named(&m, IMAGE_SENT), []);
}

#[test]
fn a_mark_shows_once_history_is_read_again_after_the_screenshot_left() {
    let mut m = stored(&[(PageEventKind::User, MINE)]);
    assert_eq!(screen_marks(&m), [], "a picture not yet sent reads as none");
    m.chat.fixture_update(|threads, _| {
        threads.events_changed(MAIN);
        page(
            threads,
            &[(
                PageEventKind::HeldTurn {
                    screen: HeldScreen::Screen,
                },
                MINE,
            )],
        );
    });
    m.change(Change::Publish);
    assert_eq!(
        screen_marks(&m)
            .iter()
            .map(|&(_, o, p)| (o, p))
            .collect::<Vec<_>>(),
        [(1.0, true)]
    );
}

#[test]
fn a_failed_bubble_dims_its_fill_and_keeps_its_words() {
    let m = stored(&[
        (PageEventKind::User, "Sent words"),
        (PageEventKind::FailedUser, "Failed words"),
    ]);
    assert_eq!(
        (m.bubble("You: Sent words"), m.bubble("You: Failed words")),
        (0xE3E0_FBFF, 0xE3E0_FB80)
    );
    let colour = |words: &str| {
        m.text
            .values()
            .find(|t| t.text == words)
            .expect("the words are mounted")
            .spans[0]
            .style
            .color
    };
    assert_eq!(colour("Failed words"), colour("Sent words"));
}

/// Kumo's note that the user's turn stopped a task reads unnamed until Kumo's list names the task,
/// then its two sentences while the task waits, with Carry on named for the task, whose press
/// sends that note's Carry on; why a Carry on wasn't sent reads under it. Mutation: drop the
/// note's refusal line.
#[test]
fn a_stopped_tasks_note_reads_its_words_and_carry_on_sends_its_event() {
    use kumochi_protocol::message::{TaskFact, TaskRun, TaskRunOutcome, TaskState};

    let stopped = PageEventKind::TaskStopped {
        thread: ThreadId(5),
        run: RunId(4),
    };
    let mut m = stored(&[(PageEventKind::User, MINE), (stopped, "")]);
    assert!(m.words().contains(&"A task stopped so I could answer."));
    assert!(!m.words().contains(&"It's waiting in Tasks."));
    assert_eq!(m.control("Carry on"), None);
    m.chat.fixture_update(|threads, _| {
        threads.changed();
        let request = threads
            .requests()
            .into_iter()
            .find_map(|read| match read {
                DataToBrain::PageRequest {
                    request,
                    page: PageOf::Threads { .. },
                } => Some(request),
                _ => None,
            })
            .expect("a note reads Kumo's list");
        let task = ThreadRow {
            id: ThreadId(5),
            title: "Pricing notes".into(),
            updated_ms: 5,
            kind: ThreadKind::Thread,
            choice: None,
            task: Some(TaskFact {
                latest_run: Some(TaskRun {
                    id: RunId(4),
                    outcome: TaskRunOutcome::Interrupted,
                }),
                last_activity_ms: 5,
                state: TaskState::NeedsYou,
            }),
            last_line: String::new(),
            app: None,
        };
        threads.receive(
            DataToShell::ThreadList {
                request,
                threads: vec![task],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    let words = m.words();
    assert!(words.contains(&"Pricing notes stopped so I could answer."));
    assert!(words.contains(&"It's waiting in Tasks."));
    let button = m
        .control("Carry on Pricing notes")
        .expect("named for its task");
    m.press_node(button);
    assert!(matches!(m.sent(), Ok(Input::CarryOn(EventId(2)))));
    assert!(m.quiet());
    let busy = "Still answering earlier messages. Try again in a moment.";
    assert!(!m.words().contains(&busy));
    let refused = kumochi_shell_core::strings::Text::TurnBusy;
    m.chat.note_refused_for_tests(EventId(2), refused);
    m.change(Change::Publish);
    assert!(m.words().contains(&busy));
}

#[expect(
    clippy::too_many_lines,
    reason = "one click in the second part of a stored answer, and which part shows it"
)]
#[test]
fn a_multipart_answers_card_shows_only_under_the_part_that_linked_it() {
    use kumochi_protocol::preview::PreviewText;
    use kumochi_shell_core::threads::chat::RowKey;
    use nsh_core::desktop::{DesktopCommand, MenuItem};
    use nsh_core::keymap::Modifiers;
    use nsh_core::{ContextMenuEvent, ROOT_ID};

    use crate::platform::shell::chat::PreviewShown;

    const LINK: &str = "https://start.example/guide";
    let run = RunId(7);
    let part = |id, text: &str| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run: Some(run),
        kind: PageEventKind::AssistantText,
        text: text.to_owned(),
        cut: false,
        written: false,
    };
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![
                    part(1, "First the plan."),
                    part(2, &format!("Then the link: [the guide]({LINK}).")),
                ],
                next: None,
            },
            1,
        );
    });
    m.change(Change::Publish);
    let link = m
        .text
        .values()
        .flat_map(|t| {
            t.link_hrefs.iter().map(move |href| {
                (
                    href.href.to_string(),
                    t.links[usize::try_from(href.link).expect("a link index fits")].node,
                )
            })
        })
        .find_map(|(href, node)| (href == LINK).then_some(node))
        .expect("the guide link is mounted");
    let at = point(px(1.0), px(1.0));
    assert!(m.core.component_event(
        link,
        EventKind::ContextMenu,
        &EventPayload::ContextMenu(ContextMenuEvent::new(at, at, Modifiers::default(), None))
    ));
    let mut menu = None;
    m.flush_with_mounts(Frames::Advance, |item| {
        if let MountItem::Command {
            command: Command::Desktop(command),
            ..
        } = item
            && let DesktopCommand::PopupMenu { items, .. } = command.as_ref()
        {
            menu = Some(items.to_vec());
        }
    });
    let wanted = crate::words::catalog().get(kumochi_shell_core::strings::Text::ChatLoadPreview);
    let load = menu
        .expect("the link's menu was asked of the platform")
        .iter()
        .find_map(|item| match item {
            MenuItem::Action(action)
                if {
                    let label: &str = &action.label;
                    label == wanted.as_str()
                } =>
            {
                Some(action.id)
            }
            _ => None,
        })
        .expect("Load preview is in the menu");
    assert!(m.core.component_event(
        ROOT_ID,
        EventKind::Menu,
        &EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(load)))])
    ));
    m.settle();
    let key = RowKey::Event(EventId(2));
    let Ok(Input::LoadPreview { key: asked, url }) = m.sent() else {
        panic!("Load preview asks for the clicked link");
    };
    assert_eq!((asked, url.as_str()), (key, LINK));
    m.chat.fixture_preview(
        key,
        LINK,
        PreviewShown::Loaded(PreviewText {
            title: Some("The guide".into()),
            description: None,
            host: Some("final.example".into()),
        }),
    );
    m.change(Change::Publish);
    let words = m.words();
    assert_eq!(
        words
            .iter()
            .filter(|word| **word == "final.example")
            .count(),
        1,
        "one card, under the part that linked it: {words:?}"
    );
    let owner = m.shared(m.word("final.example"), m.word("Then the link"));
    assert!(
        !m.above(m.word("First the plan.")).contains(&owner),
        "the card is under part 2's row, not part 1's"
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "one click through the menu, one answer, and what the row shows"
)]
#[test]
fn a_load_preview_click_shows_the_answered_host_and_title_without_remounting_its_row() {
    use kumochi_protocol::preview::PreviewText;
    use kumochi_shell_core::strings::Text;
    use kumochi_shell_core::threads::chat::RowKey;
    use nsh_core::desktop::{DesktopCommand, MenuItem};
    use nsh_core::keymap::Modifiers;
    use nsh_core::{ContextMenuEvent, ROOT_ID};

    use crate::platform::shell::chat::PreviewShown;
    use crate::words::catalog;

    const LINK: &str = "https://start.example/guide";
    let row = || PageEvent {
        id: EventId(1),
        created_ms: 0,
        run: None,
        kind: PageEventKind::AssistantText,
        text: format!("Read [the guide]({LINK}) today."),
        cut: false,
        written: false,
    };
    let page_with_link = |threads: &mut Threads| {
        let request = request(threads, &older(None));
        threads.receive(
            DataToShell::Page {
                request,
                thread: MAIN,
                events: vec![row()],
                next: None,
            },
            1,
        );
    };
    let mut m = Mounted::new(0);
    m.chat.fixture_update(|threads, _| page_with_link(threads));
    m.change(Change::Publish);
    let link = m
        .text
        .values()
        .flat_map(|t| {
            t.link_hrefs.iter().map(move |href| {
                (
                    href.href.to_string(),
                    t.links[usize::try_from(href.link).expect("a link index fits")].node,
                )
            })
        })
        .find_map(|(href, node)| (href == LINK).then_some(node))
        .expect("the guide link is mounted");

    // A right click on the link asks the platform for its menu; choose Load preview.
    let at = point(px(1.0), px(1.0));
    assert!(
        m.core.component_event(
            link,
            EventKind::ContextMenu,
            &EventPayload::ContextMenu(ContextMenuEvent::new(at, at, Modifiers::default(), None))
        ),
        "the link opens its menu"
    );
    let mut menu = None;
    m.flush_with_mounts(Frames::Advance, |item| {
        if let MountItem::Command {
            command: Command::Desktop(command),
            ..
        } = item
            && let DesktopCommand::PopupMenu { items, .. } = command.as_ref()
        {
            menu = Some(items.to_vec());
        }
    });
    let wanted = catalog().get(Text::ChatLoadPreview);
    let load = menu
        .expect("the link's menu was asked of the platform")
        .iter()
        .find_map(|item| match item {
            MenuItem::Action(action)
                if {
                    let label: &str = &action.label;
                    label == wanted.as_str()
                } =>
            {
                Some(action.id)
            }
            _ => None,
        })
        .expect("Load preview is in the menu");
    assert!(
        m.core.component_event(
            ROOT_ID,
            EventKind::Menu,
            &EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(load)))])
        ),
        "the menu reports the choice"
    );
    m.settle();
    let key = RowKey::Event(EventId(1));
    let Ok(Input::LoadPreview { key: asked, url }) = m.sent() else {
        panic!("Load preview asks for the clicked link");
    };
    assert_eq!((asked, url.as_str()), (key, LINK));

    // The answer arrives later, as the brain sends it, and the mounted row shows it.
    let answer = |m: &mut Mounted, shown: PreviewShown| {
        m.chat.fixture_preview(key, LINK, shown);
        m.change(Change::Publish);
    };
    answer(&mut m, PreviewShown::Loading);
    let loading = catalog().get(Text::ChatLoadingPreview);
    assert!(
        m.words().contains(&loading.as_str()),
        "the click shows its request waiting"
    );
    answer(
        &mut m,
        PreviewShown::Loaded(PreviewText {
            title: Some("The guide".into()),
            description: None,
            host: Some("final.example".into()),
        }),
    );
    let words = m.words();
    assert!(
        words.contains(&"final.example"),
        "the final host shows: {words:?}"
    );
    assert!(words.contains(&"The guide"), "the title shows: {words:?}");
}

/// A page of the conversation: six messages, a run's ten notes and answer, then more messages, all
/// from one day.
fn one_day() -> Vec<PageEvent> {
    use kumochi_protocol::message::{CallOutcome, Tool};
    let words = "A message with a few words that wraps at a narrow width, as a person writes it.";
    let note = "The shape was rejected, so the background goes first and then the label over it.";
    let call = |call, outcome| PageEventKind::ToolCall {
        call,
        tool: Tool::Draw,
        outcome,
    };
    let mut events = vec![(PageEventKind::User, words); 6];
    events.push((call(0, CallOutcome::Error), ""));
    events.extend(vec![(PageEventKind::Note, note); 10]);
    events.push((call(1, CallOutcome::Done), ""));
    events.push((PageEventKind::AssistantText, "Done."));
    events.extend(vec![(PageEventKind::User, words); 14]);
    let mut page: Vec<_> = (1..)
        .zip(events)
        .map(|(id, (kind, text))| PageEvent {
            id: EventId(id),
            created_ms: 0,
            run: (!matches!(kind, PageEventKind::User)).then_some(RunId(7)),
            text: match kind {
                PageEventKind::Note => format!("Note {id}. {text}"),
                _ => text.into(),
            },
            kind,
            cut: false,
            written: false,
        })
        .collect();
    page.reverse();
    page
}

/// Hands the shell `events` as the page before `before`, with older ones before `next`.
fn receive_day(m: &mut Mounted, before: Option<u64>, events: Vec<PageEvent>, next: Option<u64>) {
    m.chat.fixture_update(|threads, _| {
        let request = request(threads, &older(before));
        let page = DataToShell::Page {
            request,
            thread: MAIN,
            events,
            next: next.map(EventId),
        };
        threads.receive(page, 1);
    });
    m.change(Change::Publish);
}

/// Scrolls as the reader does until `inset` points of row `index` are above the list's top.
fn read_into(m: &mut Mounted, index: u32, inset: f32) {
    let mut y = 0.0;
    loop {
        m.move_to(y);
        m.settle();
        let at = m.position();
        if at.index > index || at.index == index && at.offset.0 >= inset {
            break;
        }
        y += 2.0;
        assert!(y < 2000.0, "row {index} is in the list");
    }
    m.scroll(y + 2.0);
    m.settle();
    m.scroll(y);
    apply_reader_inputs(m);
    m.settle();
    let at = m.position();
    assert!(
        at.index == index && (at.offset.0 - inset).abs() < 2.5,
        "{at:?}"
    );
}

/// Opens the activity row at `index`, and lets it take its height.
fn open_work(m: &mut Mounted, index: u32) {
    read_into(m, index, 0.0);
    press_work(m);
}

fn press_work(m: &mut Mounted) {
    let words = m.words();
    let row = words.into_iter().find(|w| w.contains("tool call"));
    let row = row.expect("the activity row").to_owned();
    m.press(&row);
    m.settle();
}

/// Mutations: keep an activity row's place by the message under it; restore a list that has no
/// height.
#[test]
fn a_place_in_an_activity_row_or_on_a_day_heading_stays_when_the_list_changes_around_it() {
    let day = |m: &mut Mounted, more: usize| {
        let mut events = one_day();
        for _ in 0..more {
            let mut newest = events[0].clone();
            newest.id = EventId(newest.id.0 + 1);
            events.insert(0, newest);
        }
        receive_day(m, None, events, None);
    };
    for (index, inset, opened) in [
        (0, -20.0, false),
        (0, 4.0, false),
        (7, 8.0, false),
        (7, 60.0, true),
    ] {
        for step in [
            "taller",
            "shorter",
            "hidden",
            "tab",
            "a new message",
            "opened, tab",
        ] {
            let mut m = Mounted::new(0);
            day(&mut m, 0);
            if opened {
                open_work(&mut m, 7);
            }
            read_into(&mut m, index, inset);
            let before = m.position();
            let size = |m: &mut Mounted, height| {
                m.core
                    .set_viewport(Size::new(Points(480.0), Points(height)));
                m.settle();
            };
            match step {
                "taller" => size(&mut m, 280.0),
                "shorter" => size(&mut m, 200.0),
                "hidden" => {
                    size(&mut m, 0.0);
                    size(&mut m, 240.0);
                }
                "tab" | "opened, tab" => {
                    if step != "tab" && index == 7 && !opened {
                        press_work(&mut m);
                    }
                    m.change(Change::Active(false));
                    m.change(Change::Active(true));
                }
                _ => {
                    m.chat
                        .fixture_update(|threads, _| threads.events_changed(MAIN));
                    day(&mut m, 1);
                }
            }
            for _ in 0..3 {
                m.settle();
            }
            let after = m.position();
            assert!(
                after.index == before.index && (after.offset.0 - before.offset.0).abs() < 0.5,
                "row {index}, opened {opened}, {step}: {before:?}, then {after:?}"
            );
        }
    }
}

/// The conversation from the middle of its run, and the older page with the start of it.
fn mid_run() -> (Vec<PageEvent>, Vec<PageEvent>) {
    one_day().into_iter().partition(|e| e.id >= EventId(12))
}

/// A day's line is kept by the row under it, whose height is its own business. Mutation: keep the
/// line by the first message under it.
#[test]
fn a_place_on_a_day_heading_stays_when_the_activity_row_under_it_changes_height() {
    let on_the_day = |opened| {
        let mut m = Mounted::new(0);
        receive_day(&mut m, None, mid_run().0, None);
        if opened {
            open_work(&mut m, 1);
        }
        read_into(&mut m, 0, 4.0);
        let at = m.position();
        (m, at)
    };
    let kept = |m: &mut Mounted, before: ListScrollPosition| {
        for _ in 0..3 {
            m.settle();
        }
        let after = m.position();
        assert!(
            after.index == before.index && (after.offset.0 - before.offset.0).abs() < 0.5,
            "{before:?}, then {after:?}"
        );
    };

    let (mut m, before) = on_the_day(false);
    press_work(&mut m);
    m.change(Change::Active(false));
    m.change(Change::Active(true));
    kept(&mut m, before);

    let (mut m, before) = on_the_day(true);
    m.core.set_viewport(Size::new(Points(380.0), Points(240.0)));
    kept(&mut m, before);
}

/// An older page can bring the start of an activity row's run, which goes into the top of that row.
/// Mutation: keep the place by the row.
#[test]
fn older_work_going_into_an_activity_row_leaves_what_is_under_it_in_place() {
    // Under the loading line: on the day's line, then in the activity row. The page also comes
    // while another tab hides Chat.
    for (index, inset, opened, hidden) in [
        (1, 4.0, true, false),
        (2, 8.0, false, false),
        (2, 120.0, true, false),
        (2, 120.0, true, true),
    ] {
        let mut m = Mounted::new(0);
        m.core.set_viewport(Size::new(Points(480.0), Points(480.0)));
        let (newer, before) = mid_run();
        receive_day(&mut m, None, newer, Some(12));
        if opened {
            open_work(&mut m, 1);
        }
        m.scroll(0.0);
        m.settle();
        m.press("Older messages");
        apply_reader_inputs(&mut m);
        m.change(Change::Publish);
        read_into(&mut m, index, inset);
        let at = seen_at(&m, "Done.");
        if hidden {
            m.change(Change::Active(false));
        }
        receive_day(&mut m, Some(12), before, None);
        if hidden {
            m.change(Change::Active(true));
        }
        for _ in 0..3 {
            m.settle();
        }
        assert_kept(&m, "Done.", at);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum WorkRow {
    Closed,
    Opened,
}

/// The conversation from the middle of its run, read `inset` into the activity row, with the start
/// of the run asked for.
fn asked_in_work(newer: Vec<PageEvent>, inset: f32, row: WorkRow) -> Mounted {
    let mut m = Mounted::new(0);
    receive_day(&mut m, None, newer, Some(12));
    if row == WorkRow::Opened {
        open_work(&mut m, 1);
    }
    m.scroll(0.0);
    m.settle();
    m.press("Older messages");
    apply_reader_inputs(&mut m);
    m.change(Change::Publish);
    read_into(&mut m, 2, inset);
    m
}

/// A narrower panel leaves what is far under a tall activity row unmeasured at its width, be it a
/// message or the next day's line. Mutation: ask for the size of the row a place is held by.
#[test]
fn older_work_going_into_a_tall_activity_row_keeps_a_reader_in_a_narrower_panel() {
    for (midnight, moved) in [(false, true), (true, true), (false, false)] {
        let (mut newer, before) = mid_run();
        if midnight {
            for event in newer.iter_mut().filter(|e| e.id >= EventId(19)) {
                event.created_ms = 86_400_000;
            }
        }
        let mut m = asked_in_work(newer, 8.0, WorkRow::Opened);
        m.core.set_viewport(Size::new(Points(240.0), Points(120.0)));
        for _ in 0..3 {
            m.settle();
        }
        if moved {
            let y = m.physical_sample().offset.y.0;
            m.scroll(y + 6.0);
            apply_reader_inputs(&mut m);
            m.settle();
        }
        let under = m.core.measure(m.word("Done.")).expect("the answer");
        assert!(
            under.frame.size.width > m.physical_sample().size.width,
            "what is under the row still has its size from the wider panel"
        );
        let at = seen_at(&m, "Note 12.");
        receive_day(&mut m, Some(12), before, None);
        for _ in 0..3 {
            m.settle();
        }
        assert_kept(&m, "Note 12.", at);
    }
}

/// A narrower panel moves a place in a closed activity row past its end, as the row's one line
/// doesn't rewrap. The older page moves it no further. Mutation: estimate the place for the new width
/// again.
#[test]
fn older_work_going_into_a_closed_activity_row_adds_nothing_to_a_narrower_panels_move() {
    let (newer, before) = mid_run();
    let mut m = asked_in_work(newer, 20.0, WorkRow::Closed);
    m.core.set_viewport(Size::new(Points(240.0), Points(240.0)));
    for _ in 0..3 {
        m.settle();
    }
    let at = seen_at(&m, "Done.");
    receive_day(&mut m, Some(12), before, None);
    for _ in 0..3 {
        m.settle();
    }
    assert_kept(&m, "Done.", at);
}

/// A list made again has measured nothing yet, so the row keeps its own place. Mutation: drop the
/// place when the row isn't measured.
#[test]
fn older_work_arriving_while_chat_is_closed_keeps_the_reader_in_the_activity_row() {
    let (newer, before) = mid_run();
    let mut m = asked_in_work(newer, 120.0, WorkRow::Opened);
    let at = m.position();
    m.change(Change::Active(false));
    m.change(Change::Open(false));
    receive_day(&mut m, Some(12), before, None);
    m.change(Change::Open(true));
    m.change(Change::Active(true));
    for _ in 0..3 {
        m.settle();
    }
    let after = m.position();
    assert!(
        after.index == 7 && (after.offset.0 - at.offset.0).abs() < 0.5,
        "{at:?}, then {after:?}"
    );
}

/// Under each message meant to carry the screen that didn't, held or typed, sent or failed, its
/// reason in plain text a screen reader finds, and nothing under one with nothing to explain.
/// Mutations: leave the reason out; hide it from a screen reader.
#[test]
fn a_message_without_its_screenshot_says_why_under_it() {
    use HeldScreen::{NotIncluded, Withdrawn};
    use kumochi_protocol::message::RepeatHow;

    const WHY: &str = "Screen not included: ";
    for (screen, why) in [
        (
            NotIncluded(ScreenClass::ModelCantSee),
            "screen sharing isn't available with this model",
        ),
        (
            NotIncluded(ScreenClass::NotReady),
            "the screen wasn't ready",
        ),
        (
            NotIncluded(ScreenClass::NothingThere),
            "nothing under the pointer",
        ),
        (
            NotIncluded(ScreenClass::CantShare),
            "that window can't be shared",
        ),
        (
            NotIncluded(ScreenClass::Unreadable),
            "something is drawn over the window under your pointer, so I couldn't tell which one you meant",
        ),
        (
            NotIncluded(ScreenClass::TooLarge),
            "the screenshot was too large",
        ),
        (
            NotIncluded(ScreenClass::Changed),
            "it changed while the screenshot was being taken",
        ),
        (Withdrawn, "you turned screen sharing off"),
    ] {
        for kind in [
            PageEventKind::HeldTurn { screen },
            PageEventKind::FailedHeldTurn { screen },
            not_sent(Some(screen)),
            PageEventKind::Repeated {
                how: RepeatHow::AskAgain,
                failure: None,
                screen: Some(screen),
            },
        ] {
            let m = stored(&[(kind, MINE)]);
            let line = m.word(WHY);
            assert_eq!(m.text[&line].text.as_str(), format!("{WHY}{why}"));
            assert!(
                (m.above(line).iter())
                    .all(|node| m.props.get(node).is_none_or(|p| !p.accessibility.hidden)),
                "{screen:?}: a screen reader finds it"
            );
            let top = |node| -> f32 {
                (m.above(node).into_iter())
                    .filter_map(|id| m.core.measure(id))
                    .map(|place| place.frame.origin.y.0)
                    .sum()
            };
            assert!(top(line) > top(m.word(MINE)), "{screen:?}: under the words");
        }
    }
    for kind in [
        PageEventKind::User,
        PageEventKind::HeldTurn {
            screen: HeldScreen::Screen,
        },
        PageEventKind::HeldTurn {
            screen: HeldScreen::Image,
        },
        not_sent(Some(HeldScreen::Unsent)),
    ] {
        let m = stored(&[(kind, MINE)]);
        assert!(!m.words().iter().any(|word| word.starts_with(WHY)));
    }
}

/// A line that comes or goes under a message in view changes its row's height and moves no reader:
/// one at the end stays there, and one inside a row keeps their place in it. Mutation: give the
/// person's column a largest width and no width.
#[test]
fn a_line_that_comes_or_goes_under_a_message_moves_no_reader() {
    const WHY: &str = "Screen not included: something is drawn over";
    let screen = HeldScreen::NotIncluded(ScreenClass::Unreadable);
    let day = |m: &mut Mounted, id: Option<u64>, kind: &PageEventKind| {
        m.chat
            .fixture_update(|threads, _| threads.events_changed(MAIN));
        let mut events = one_day();
        // The newest is first.
        let at = id.map_or(Some(0), |id| {
            events.iter().position(|e| e.id == EventId(id))
        });
        events[at.expect("the message")].kind = kind.clone();
        receive_day(m, None, events, None);
        for _ in 0..3 {
            m.settle();
        }
    };
    let bottom = |m: &Mounted, id| {
        let at = m.core.measure(id).expect("laid out");
        (at.page.y + at.frame.size.height).0
    };
    for scale in [1.0, 2.25] {
        // Whose line it is, and the row being read: that message, the one before it, or the end.
        for (id, index) in [(Some(3), Some(3)), (Some(3), Some(2)), (None, None)] {
            let mut m = Mounted::new(0);
            m.core.set_font_scale(scale);
            m.core.set_viewport(Size::new(Points(480.0), Points(480.0)));
            day(&mut m, id, &PageEventKind::User);
            if let Some(index) = index {
                read_into(&mut m, index, 8.0);
            }
            let place = m.position();
            for kind in [PageEventKind::HeldTurn { screen }, PageEventKind::User] {
                day(&mut m, id, &kind);
                let shown = kind != PageEventKind::User;
                assert_eq!(m.words().iter().any(|w| w.starts_with(WHY)), shown);
                if shown {
                    let (line, list) = (m.word(WHY), m.list());
                    let above = m.above(line);
                    let row = (above.iter()).find(|id| m.parents.get(id) == Some(&list));
                    let row = bottom(&m, *row.expect("its row"));
                    let line = bottom(&m, line);
                    assert!(
                        line <= row + 1.0,
                        "{scale}×: {line} is past its row's {row}"
                    );
                }
                if index.is_some() {
                    let now = m.position();
                    assert!(
                        now.index == place.index && (now.offset.0 - place.offset.0).abs() < 0.5,
                        "at {scale}×, {shown}: {place:?}, then {now:?}"
                    );
                } else {
                    assert_eq!(m.physical_sample().offset.y.0, m.end(), "{scale}×, {shown}");
                }
            }
        }
    }
}
