//! Every page, panel, card and question at larger text in small windows, through one audit.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use kumochi_protocol::message::{
    AccountEmail, AccountView, CallOutcome, ClaudeCodeView, ConnectionKind, ConnectionsView,
    DataToBrain, DataToShell, DeliveryProof, Effort, EventId, GitHubLogin, GitHubView,
    HistoryFailure, HistoryFailureCause, KeyRejection, KeyView, ModelChoice, ModelSlug, PageEvent,
    PageEventKind, PageOf, Phase, PlanState, RepeatHow, RunId, ThreadId, Tool, UserCode,
};
use kumochi_shell_core::connections::{Connections, Surface};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::navigation::{Section, SettingsTarget};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{Group, List, Pending, Tally};
use kumochi_shell_core::threads::chat::Connected;
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{Component, Environment, JsEvent, NoEvent, Root, Scope};
use nsh_core::{
    AccessibilityRole, AttributedText, Bounds, Command, Core, EdgeInsets, EventKind, EventPayload,
    MountItem, NodeId, Point, Points, PressEvent, Size, TextEngine as _, ViewKind, ViewProps,
    ViewStyle,
};

use super::*;
use crate::platform::TextEngine;
use crate::platform::chat_view::Conversation;
use crate::platform::settings_view::Settings;
use crate::platform::shell::chat::compose::{Asking, Composer};
use crate::platform::shell::chat::pick::{ChipShown, ModelShown};
use crate::platform::shell::chat::tasks::{
    Card, CardLine, CardQuestion, Cards, Opened, Stopped, StoppedBy,
};
use crate::platform::shell::chat::{Chat, Input};
use crate::platform::shell::connections::Projection;
use crate::words::catalog;

const LONG_TITLE: &str = "Plan the spring trip to Lisbon with Grandma and the cousins";
const SCALES: [f32; 3] = [1.0, 1.5, 2.25];

type Made = Box<dyn FnOnce() -> (ViewState, Option<Settings>)>;

/// One thing to show: how to make its state, and where the panel or the pop-out lands.
struct Scene {
    make: Made,
    land: Landing,
    after: Option<Box<dyn FnOnce(ViewState)>>,
}

thread_local! {
    static SCENE: RefCell<Option<Scene>> = const { RefCell::new(None) };
}

/// The docked panel on the scene.
struct Dock;

impl Component for Dock {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let scene = SCENE.take().expect("a scene");
        let (state, settings) = (scene.make)();
        let (send, _reports) = async_channel::unbounded();
        let panel = Panel::make(send, Owner::current(), None, None, settings, state);
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        let header = panel.header.get().expect("the mounted header");
        header.navigate(None, panel.view, |n| match scene.land {
            Landing::Tab(tab) => n.choose(tab, Intent::Activated),
            Landing::Settings(target) => n.settings(Some(target)),
        });
        if let Some(after) = scene.after {
            spawn(async move { after(state) });
        }
        bodies
    }
}

/// The pop-out on the scene, in a window of its own.
struct Window;

impl Component for Window {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::popout::Popout;
        use crate::platform::shell::{Told, WindowAsk};
        use crate::ui::kumo::view::HeaderKumo;
        use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
        use kumochi_shell_core::voice::level::VoiceLevel;
        use nsh_core::element::computed;

        let scene = SCENE.take().expect("a scene");
        let (state, settings) = (scene.make)();
        let (send, _reports) = async_channel::unbounded();
        let [Some(Effect::ShowWindow { generation, .. }), ..] =
            Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Tasks))
        else {
            panic!("a window was asked");
        };
        Popout::new(
            Owner::current(),
            send,
            state,
            signal(Mood::Ready),
            settings.unwrap_or_else(|| Settings::new(crate::platform::shortcut_section)),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        )
        .ask(WindowAsk::Show {
            generation,
            landing: scene.land,
        });
        if let Some(after) = scene.after {
            spawn(async move { after(state) });
        }
        view()
    }
}

/// A mounted surface, and the window or dialog looked at in it.
struct Shown {
    core: Core<TextEngine>,
    items: Vec<MountItem>,
    extent: Size<Points>,
    top: Option<NodeId>,
    /// An overlay looked at alone, and the room it has in its window's coordinates.
    over: Option<(NodeId, Bounds<Points>)>,
}

/// What rounding to whole pixels may move an edge by.
const SLACK: f32 = 1.0;

/// What is mounted now, by node.
#[derive(Default)]
struct Tree {
    parent: HashMap<NodeId, NodeId>,
    kind: HashMap<NodeId, ViewKind>,
    text: HashMap<NodeId, Arc<AttributedText>>,
    props: HashMap<NodeId, Box<ViewProps>>,
    style: HashMap<NodeId, Box<ViewStyle>>,
    content: HashMap<NodeId, Size<Points>>,
    inputs: HashSet<NodeId>,
    sideways: HashSet<NodeId>,
    order: Vec<NodeId>,
}

impl Tree {
    fn of(items: &[MountItem]) -> Self {
        let mut tree = Self::default();
        for item in items {
            match item {
                MountItem::Create { id, kind } => {
                    tree.kind.insert(*id, *kind);
                }
                MountItem::Insert { parent, child, .. } => {
                    tree.parent.insert(*child, *parent);
                }
                MountItem::Text { id, text, .. } => {
                    tree.text.insert(*id, Arc::clone(text));
                }
                MountItem::ViewProps { id, props } => {
                    tree.props.insert(*id, props.clone());
                }
                MountItem::ViewStyle { id, style } => {
                    tree.style.insert(*id, style.clone());
                }
                MountItem::ScrollContent { id, size } => {
                    tree.content.insert(*id, *size);
                }
                MountItem::ScrollConfig { id, horizontal, .. } if *horizontal => {
                    tree.sideways.insert(*id);
                }
                MountItem::Input { id, .. } => {
                    tree.inputs.insert(*id);
                }
                MountItem::TreeOrder(order) => tree.order.clone_from(order),
                _ => {}
            }
        }
        tree
    }

    /// `id`'s ancestors, nearest first, up to the window or dialog that holds it.
    fn around(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.parent.get(&id).copied(), |at| {
            if self.kind.get(at) == Some(&ViewKind::Modal) {
                return None;
            }
            self.parent.get(at).copied()
        })
    }

    fn host(&self, id: NodeId) -> Option<NodeId> {
        self.around(id)
            .find(|at| self.kind.get(at) == Some(&ViewKind::Modal))
    }

    fn scroll(&self, id: NodeId) -> Option<NodeId> {
        self.around(id)
            .find(|at| self.kind.get(at) == Some(&ViewKind::Scroll))
    }

    fn drawn(&self, id: NodeId) -> bool {
        std::iter::once(id).chain(self.around(id)).all(|at| {
            self.style
                .get(&at)
                .is_none_or(|s| !s.hidden && s.opacity > 0.0)
                && self.props.get(&at).is_none_or(|p| !p.accessibility.hidden)
        })
    }

    /// The nearest thing a person would call `id` by.
    fn name(&self, id: NodeId) -> String {
        if let Some(text) = self.text.get(&id) {
            return text.text.clone();
        }
        if let Some(label) = self
            .props
            .get(&id)
            .and_then(|p| p.accessibility.label.as_deref())
        {
            return format!("[{label}]");
        }
        self.text
            .iter()
            .filter(|(text, _)| self.around(**text).any(|at| at == id))
            .map(|(_, text)| format!("[{}]", text.text))
            .max()
            .unwrap_or_else(|| "[unnamed]".to_owned())
    }
}

/// One thing wrong, and what kind of wrong it is.
type Fault = (&'static str, String);

impl Shown {
    /// `root` is the app's own window, the dock's, which `window()` reads whatever is mounted.
    fn mount<C: Component<Props = ()>>(
        (extent, root): ([f32; 2], [f32; 2]),
        scale: f32,
        rtl: bool,
        culls: bool,
    ) -> Self {
        let extent = size(px(extent[0]), px(extent[1]));
        let mut core = Core::new(TextEngine::default(), extent);
        core.set_content_culling(culls);
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.set_font_scale(scale);
        let bounds = Bounds::new(Point::default(), extent);
        core.set_environment(Environment {
            window: size(px(root[0]), px(root[1])),
            window_state: Some(WindowState::new(bounds, WindowPlacement::default())),
            font_scale: scale,
            rtl,
            os: nsh_core::platform::Os::Windows,
            idiom: nsh_core::platform::Idiom::Desktop,
            ..Environment::default()
        });
        core.set_tree_order_tracking(true);
        core.mount_root(&Root::new::<C>(|| ()));
        let mut shown = Self {
            core,
            items: Vec::new(),
            extent,
            top: None,
            over: None,
        };
        shown.settle();
        let window = shown.items.iter().find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Desktop(command),
            } if matches!(**command, nsh_core::desktop::DesktopCommand::OpenWindow(_)) => Some(*id),
            _ => None,
        });
        if let Some(window) = window {
            shown.core.component_event(
                window,
                EventKind::Window,
                &EventPayload::Window(Box::new(nsh_core::desktop::WindowEvent::State(Box::new(
                    WindowState::new(bounds, WindowPlacement::default()),
                )))),
            );
            shown
                .core
                .set_root_size(window, extent, EdgeInsets::default());
            shown.top = Some(window);
        }
        shown.settle();
        shown
    }

    /// Runs what follows a change, layouts and frames included.
    fn settle(&mut self) {
        for _ in 0..6 {
            self.core.run_component_tasks();
            self.items
                .extend(self.core.commit().map_or_default(|batch| batch.items));
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                if let JsEvent::Event(id, kind, payload) = event {
                    self.core.component_event(id, kind, &payload);
                }
            }
            self.core.run_frame(Instant::now());
        }
    }

    fn bounds(&self, id: NodeId) -> Option<Bounds<Points>> {
        let node = self.core.measure(id)?;
        let shown = Bounds::new(node.page, node.frame.size);
        (shown.size.width > Points::ZERO && shown.size.height > Points::ZERO).then_some(shown)
    }

    fn controls(&self, tree: &Tree) -> Vec<NodeId> {
        let mut found: Vec<_> = tree
            .props
            .iter()
            .filter(|(id, props)| {
                tree.inputs.contains(id)
                    || self.core.listens(**id, EventKind::Press)
                        && !matches!(props.accessibility.role, AccessibilityRole::None)
                    || props.accessibility.role == AccessibilityRole::Radio
            })
            .map(|(id, _)| *id)
            .chain(tree.inputs.iter().copied())
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Presses what reads or is named `words`, the newest one where there are several.
    fn press(&mut self, words: &str) {
        let tree = Tree::of(&self.items);
        let button = self
            .controls(&tree)
            .into_iter()
            .rev()
            .find(|id| {
                self.bounds(*id).is_some()
                    && tree.drawn(*id)
                    && (tree.name(*id) == format!("[{words}]")
                        || tree.text.iter().any(|(text, t)| {
                            t.text == words && tree.around(*text).any(|at| at == *id)
                        }))
            })
            .unwrap_or_else(|| panic!("nothing to press reads {words:?}"));
        assert!(self.core.component_event(
            button,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default())
        ));
        self.settle();
    }

    /// Looks at the open question instead of the page under it.
    fn ask(mut self, words: &str) -> Self {
        self.press(words);
        self.question()
    }

    fn question(mut self) -> Self {
        let tree = Tree::of(&self.items);
        self.top = tree
            .kind
            .iter()
            .filter(|(id, kind)| {
                **kind == ViewKind::Modal
                    && Some(**id) != self.top
                    && self.core.measure(**id).is_some()
            })
            .map(|(id, _)| *id)
            .max();
        assert!(self.top.is_some(), "a question opened");
        self
    }

    fn stops(&self, tree: &Tree) -> Vec<NodeId> {
        tree.order
            .iter()
            .copied()
            .filter(|id| {
                tree.host(*id) == self.top
                    && self.bounds(*id).is_some()
                    && (tree.inputs.contains(id)
                        || tree.props.get(id).is_some_and(|p| {
                            p.focus_stop(self.core.listens(*id, EventKind::Press))
                        }))
            })
            .collect()
    }

    /// Everything wrong with what shows.
    fn audit(&mut self, scale: f32, question: bool) -> Vec<Fault> {
        let tree = Tree::of(&self.items);
        let mut faults = Vec::new();
        let over = self.over;
        let here = |id: &NodeId| {
            tree.host(*id) == self.top
                && tree.drawn(*id)
                && over.is_none_or(|(card, _)| *id == card || tree.around(*id).any(|up| up == card))
        };
        let texts: Vec<_> = tree
            .text
            .iter()
            .filter(|(id, text)| here(id) && !text.text.trim().is_empty())
            .filter_map(|(id, _)| Some((*id, self.bounds(*id)?)))
            .collect();
        let controls: Vec<_> = self
            .controls(&tree)
            .into_iter()
            .filter(here)
            .filter_map(|id| Some((id, self.bounds(id)?)))
            .collect();
        let scrolls: Vec<_> = tree
            .content
            .keys()
            .copied()
            .filter(here)
            .filter_map(|id| Some((id, self.core.measure(id)?)))
            .collect();
        assert!(!texts.is_empty(), "the surface shows words");
        let window = over.map_or(Bounds::new(Point::default(), self.extent), |(_, room)| room);

        for (id, node) in &scrolls {
            let content = tree.content[id];
            let (width, height) = (node.frame.size.width.0, node.frame.size.height.0);
            let line = 20.0 * scale;
            if width > 0.0 && content.height.0 > height + SLACK && height < line {
                faults.push((
                    "squeezed",
                    format!(
                        "{} shows {height:.0} of {:.0} points, less than one line ({line:.0})",
                        tree.name(*id),
                        content.height.0
                    ),
                ));
            }
        }
        for (id, at) in texts.iter().chain(&controls) {
            if let Some(cut) = self.cut(&tree, *id, *at, window) {
                faults.push(("cut", format!("{} {cut}", tree.name(*id))));
            }
        }
        for (id, at) in &texts {
            let text = &tree.text[id];
            let engine = TextEngine::default();
            let mut whole = AttributedText::clone(text);
            whole.max_lines = 0;
            let widest = text
                .text
                .split_whitespace()
                .map(|w| w.chars().count())
                .max()
                .unwrap_or(0);
            let line = text
                .text
                .lines()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(1)
                .max(1);
            let one = engine.measure(&engine.prepare(&whole), None).width.0;
            #[expect(clippy::cast_precision_loss, reason = "a few characters")]
            let word = one * widest as f32 / line as f32;
            if text.max_lines == 0 && word > at.size.width.0 + SLACK {
                faults.push((
                    "broken word",
                    format!(
                        "{:?} has a {word:.0} point word in {:.0}",
                        text.text, at.size.width.0
                    ),
                ));
            }
            for (control, frame) in &controls {
                if tree.around(*id).any(|up| up == *control) && !within(*at, *frame) {
                    faults.push((
                        "spills",
                        format!(
                            "{:?} {:.0}x{:.0} leaves its {:.0}x{:.0} control",
                            text.text,
                            at.size.width.0,
                            at.size.height.0,
                            frame.size.width.0,
                            frame.size.height.0
                        ),
                    ));
                }
            }
        }
        let inner: Vec<_> = scrolls
            .iter()
            .filter_map(|(id, _)| Some((*id, self.bounds(*id)?)))
            .collect();
        let boxes: Vec<_> = texts
            .iter()
            .chain(&controls)
            .chain(&inner)
            .copied()
            .collect();
        for (place, (a, at)) in boxes.iter().enumerate() {
            for (b, other) in &boxes[place + 1..] {
                if a != b
                    && overlap(*at, *other)
                    && tree.scroll(*a) == tree.scroll(*b)
                    && !tree.around(*a).any(|up| up == *b)
                    && !tree.around(*b).any(|up| up == *a)
                {
                    let mut names = [tree.name(*a), tree.name(*b)];
                    names.sort();
                    faults.push(("overlap", names.join(" over ")));
                }
            }
        }
        self.tabs(&tree, &controls, &mut faults);
        if question {
            self.whole(&tree, &texts, &controls, window, &mut faults);
        }
        faults.sort();
        faults.dedup();
        faults
    }

    /// Why no scroll can bring `at` into the window whole across, or whole at all outside a scroll.
    fn cut(
        &self,
        tree: &Tree,
        id: NodeId,
        at: Bounds<Points>,
        window: Bounds<Points>,
    ) -> Option<String> {
        for up in tree.around(id) {
            if tree.kind.get(&up) == Some(&ViewKind::Scroll) {
                let port = self.bounds(up)?;
                let side = tree.sideways.contains(&up);
                if !side && !beside(at, port) {
                    let (left, right) = (port.origin.x - at.origin.x, at.right() - port.right());
                    let (past, side) = if left > right {
                        (left, "left")
                    } else {
                        (right, "right")
                    };
                    let gone = if past > at.size.width { ", wholly" } else { "" };
                    return Some(format!(
                        "runs {:.0} points past its scroll area's {side} side{gone}",
                        past.0
                    ));
                }
                let content = tree.content.get(&up)?;
                if !side
                    && at.bottom().0
                        > port.origin.y.0 + content.height.0.max(port.size.height.0) + SLACK
                {
                    return Some("lies past where its scroll area ends".to_owned());
                }
                return self
                    .cut(tree, up, port, window)
                    .map(|cut| format!("is in a scroll area that {cut}"));
            }
            if tree.style.get(&up).is_some_and(|s| s.overflow_hidden)
                && let Some(clip) = self.bounds(up)
                && !within(at, clip)
            {
                return Some(format!(
                    "{:.0}x{:.0} is clipped to {:.0}x{:.0}",
                    at.size.width.0, at.size.height.0, clip.size.width.0, clip.size.height.0
                ));
            }
        }
        (!within(at, window)).then(|| {
            format!(
                "runs {:.0} across and {:.0} down past the window",
                (at.right() - window.right()).0.max(-at.origin.x.0).max(0.0),
                (at.bottom() - window.bottom())
                    .0
                    .max(-at.origin.y.0)
                    .max(0.0)
            )
        })
    }

    /// Whether Tab reaches every enabled control and brings it into view.
    fn tabs(
        &mut self,
        tree: &Tree,
        controls: &[(NodeId, Bounds<Points>)],
        faults: &mut Vec<Fault>,
    ) {
        let stops = self.stops(tree);
        for (id, _) in controls {
            let Some(props) = tree.props.get(id) else {
                continue;
            };
            let role = props.accessibility.role;
            let roves = stops.iter().any(|stop| {
                tree.props
                    .get(stop)
                    .is_some_and(|p| p.accessibility.role == role)
            }) && matches!(role, AccessibilityRole::Radio | AccessibilityRole::Tab);
            if !props.accessibility.state.disabled && !stops.contains(id) && !roves {
                faults.push(("no tab stop", format!("{role:?} {}", tree.name(*id))));
            }
        }
        for id in stops {
            let Some(up) = tree.scroll(id).filter(|up| tree.content.contains_key(up)) else {
                continue;
            };
            let (Some(at), Some(port)) = (self.bounds(id), self.bounds(up)) else {
                continue;
            };
            if tree.sideways.contains(&up) {
                continue;
            }
            let top = at.origin.y - port.origin.y;
            let delta =
                nsh_core::scroll::reveal_focus_delta(top, top + at.size.height, port.size.height);
            let end = (tree.content[&up].height - port.size.height).0.max(0.0);
            let rest = delta.0.clamp(0.0, end);
            let before = self.core.measure(id).expect("mounted").page.y.0;
            let (from, to) = (before - rest, before - rest + at.size.height.0);
            let shows = (to.min(port.bottom().0) - from.max(port.origin.y.0)).max(0.0);
            // NSH keeps this much clear above and below what it reveals.
            let room = port.size.height.0 - 2.0 * 16.0_f32.min(port.size.height.0 / 4.0);
            if shows + SLACK < at.size.height.0.min(room) {
                faults.push((
                    "not revealed",
                    format!("{} shows {shows:.0} points", tree.name(id)),
                ));
            } else if at.size.height.0 > port.size.height.0 + SLACK {
                faults.push((
                    "taller than its scroll area",
                    format!(
                        "{} is {:.0} in {:.0}",
                        tree.name(id),
                        at.size.height.0,
                        port.size.height.0
                    ),
                ));
            }
        }
    }

    /// Whether a question shows its title and every button whole with nothing scrolled.
    fn whole(
        &self,
        tree: &Tree,
        texts: &[(NodeId, Bounds<Points>)],
        controls: &[(NodeId, Bounds<Points>)],
        window: Bounds<Points>,
        faults: &mut Vec<Fault>,
    ) {
        let title = texts.iter().find(|(id, _)| {
            tree.props
                .get(id)
                .is_some_and(|p| p.accessibility.role == AccessibilityRole::Header)
        });
        let buttons = controls.iter().filter(|(id, _)| {
            tree.props
                .get(id)
                .is_some_and(|p| p.accessibility.role == AccessibilityRole::Button)
                && tree.scroll(*id).is_none()
        });
        for (id, at) in title.into_iter().chain(buttons) {
            if !within(*at, window) {
                faults.push((
                    "question",
                    format!("{} isn't whole in the window", tree.name(*id)),
                ));
            }
        }
    }
}

fn within(inner: Bounds<Points>, outer: Bounds<Points>) -> bool {
    beside(inner, outer)
        && inner.origin.y.0 >= outer.origin.y.0 - SLACK
        && inner.bottom().0 <= outer.bottom().0 + SLACK
}

fn beside(inner: Bounds<Points>, outer: Bounds<Points>) -> bool {
    inner.origin.x.0 >= outer.origin.x.0 - SLACK && inner.right().0 <= outer.right().0 + SLACK
}

fn overlap(a: Bounds<Points>, b: Bounds<Points>) -> bool {
    a.origin.x.0 + SLACK < b.right().0
        && b.origin.x.0 + SLACK < a.right().0
        && a.origin.y.0 + SLACK < b.bottom().0
        && b.origin.y.0 + SLACK < a.bottom().0
}

/// The top dock's panel, and the dock's own window around it, on a display's work area.
#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a display's few pixels"
)]
fn dock([width, height]: [i32; 2], scale: f32) -> ([f32; 2], [f32; 2]) {
    let place = kumochi_shell_core::presence::geometry::Position::TopCenter;
    let g = DockGeometry::new(place, [0, 0, width, height], scale, None).expect("it fits a dock");
    let points = |[_, _, width, height]: [i32; 4]| [width, height].map(|v| v as f32 / scale);
    (points(g.shapes.panel().rect), points(g.envelope))
}

/// Displays, less a 48 point taskbar: 1440p at 100%, 1080p at 200%, 720p at 200% and at 300%.
/// A dock has no smallest size of its own.
fn docks() -> [(&'static str, ([f32; 2], [f32; 2])); 4] {
    [
        ("dock", dock([2560, 1392], 1.0)),
        ("short dock", dock([1920, 984], 2.0)),
        ("small dock", dock([1280, 624], 2.0)),
        ("tiny dock", dock([1280, 576], 3.0)),
    ]
}

/// The pop-out at its smallest and at the width where Tasks shows its list beside a task, over
/// the roomy dock.
fn popouts() -> [(&'static str, ([f32; 2], [f32; 2])); 2] {
    let (_, root) = dock([2560, 1392], 1.0);
    [
        ("smallest pop-out", ([520.0, 480.0], root)),
        ("wide pop-out", ([720.0, 480.0], root)),
    ]
}

struct Found(Vec<String>);

impl Found {
    fn note(&mut self, surface: &str, place: &str, scale: f32, rtl: bool, faults: Vec<Fault>) {
        for (kind, what) in faults {
            let mut line = format!("{kind}\t{surface}\t{place}\t{scale}");
            if rtl {
                line.push_str(" rtl");
            }
            let _ = write!(line, "\t{}", what.replace('\n', " "));
            self.0.push(line);
        }
    }

    fn done(self, name: &str) {
        if let Some(folder) = std::env::var_os("KUMOCHI_SWEEP") {
            std::fs::write(std::path::Path::new(&folder).join(name), self.0.join("\n"))
                .expect("written");
        }
        assert!(
            self.0.is_empty(),
            "{} faults:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

/// Shows `scene` in every dock and window at every text size; `open` is pressed for a question.
fn sweep(found: &mut Found, name: &str, open: Option<&str>, scene: impl Fn() -> Scene) {
    for scale in SCALES {
        for (window, places) in [(false, &docks()[..]), (true, &popouts()[..])] {
            for (place, extent) in places {
                for rtl in [false, true] {
                    let mount = |culls| {
                        SCENE.set(Some(scene()));
                        let shown = if window {
                            Shown::mount::<Window>(*extent, scale, rtl, culls)
                        } else {
                            Shown::mount::<Dock>(*extent, scale, rtl, culls)
                        };
                        match open {
                            Some(words) => shown.ask(words),
                            None => shown,
                        }
                    };
                    let mut shown = mount(false);
                    let mut faults = shown.audit(scale, open.is_some());
                    if !rtl {
                        faults.extend(missing(&shown, mount(true)));
                    }
                    found.note(name, place, scale, rtl, faults);
                }
            }
        }
    }
}

/// The Tab stops that Tab passes by when far content is left out until a scroll nears it.
fn missing(all: &Shown, mut culled: Shown) -> Vec<Fault> {
    let tree = Tree::of(&all.items);
    let mut met = HashSet::new();
    let mut offsets: HashMap<NodeId, f32> = HashMap::new();
    let mut at: Option<NodeId> = None;
    for _ in 0..200 {
        let tree = Tree::of(&culled.items);
        let stops = culled.stops(&tree);
        let next = match at {
            None => stops.first(),
            Some(last) => {
                let place = tree.order.iter().position(|id| *id == last);
                stops.iter().find(|id| {
                    tree.order.iter().position(|other| other == *id) > place && **id != last
                })
            }
        };
        let Some(&id) = next else { break };
        met.insert(tree.name(id));
        at = Some(id);
        culled
            .core
            .component_event(id, EventKind::Focus, &EventPayload::None);
        if let Some(up) = tree.scroll(id).filter(|up| !tree.sideways.contains(up))
            && let (Some(at), Some(port), Some(content)) =
                (culled.bounds(id), culled.bounds(up), tree.content.get(&up))
        {
            let top = at.origin.y - port.origin.y;
            let by =
                nsh_core::scroll::reveal_focus_delta(top, top + at.size.height, port.size.height);
            let end = (content.height - port.size.height).0.max(0.0);
            let offset = offsets.entry(up).or_default();
            *offset = (*offset + by.0).clamp(0.0, end);
            culled
                .core
                .set_scroll_offset(up, Point::new(px(0.0), px(*offset)), 0);
        }
        culled.settle();
    }
    all.stops(&tree)
        .into_iter()
        .map(|id| tree.name(id))
        .filter(|name| !met.contains(name))
        .map(|name| ("lost tab stop", name))
        .collect()
}

const MAIN: ThreadId = ThreadId(2);

/// A chat whose page shows these events, oldest first.
fn chat(events: &[(PageEventKind, &str)]) -> Chat {
    let chat = Chat::default();
    chat.fixture_update(|threads, runs| {
        runs.settings(MAIN);
        threads.connected();
        threads.show_for(Some(MAIN));
    });
    chat.fixture_input(&Input::Enter);
    chat.fixture_update(|threads, _| {
        let request = threads
            .requests()
            .into_iter()
            .find_map(|message| match message {
                DataToBrain::PageRequest {
                    request,
                    page:
                        PageOf::Events {
                            thread: MAIN,
                            before: None,
                        },
                } => Some(request),
                _ => None,
            })
            .expect("the first Chat page was requested");
        let mut page: Vec<_> = (1..)
            .zip(events)
            .map(|(id, (kind, text))| PageEvent {
                id: EventId(id),
                created_ms: 0,
                run: None,
                kind: kind.clone(),
                text: (*text).into(),
                cut: false,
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
    });
    chat
}

fn failed(cause: HistoryFailureCause, delivery: DeliveryProof) -> PageEventKind {
    PageEventKind::ConnectionFailed {
        failure: HistoryFailure { cause, delivery },
        screen: None,
    }
}

const ASKED: &str = "What changed in the release notes since Tuesday?";

fn on_chat(chat: impl Fn() -> Chat + 'static, composer: Composer) -> Scene {
    Scene {
        make: Box::new(move || {
            let state = ViewState::with_chat(Conversation::new(chat()), None);
            state.composer(composer);
            (state, Some(settings(signed_out())))
        }),
        land: Landing::Tab(Tab::Chat),
        after: None,
    }
}

fn online() -> Composer {
    Composer {
        online: true,
        chip: ChipShown {
            model: ModelShown::Model {
                name: "GPT-6.2 Astra".into(),
                effort: Some(Effort::XHigh),
            },
            ..ChipShown::default()
        },
        slot: Some((
            kumochi_shell_core::custody::SlotKey::Kumo,
            kumochi_shell_core::custody::Custody::default().pane(),
        )),
        ..Composer::default()
    }
}

#[test]
fn every_chat_row_and_card_fits() {
    let mut found = Found(Vec::new());
    let answered = || {
        vec![
            (PageEventKind::User, ASKED),
            (
                PageEventKind::AssistantText,
                "**Two** things changed.\n\n- The dock\n- The tasks page",
            ),
        ]
    };
    let mut pages: Vec<(&str, Vec<(PageEventKind, &str)>)> =
        vec![("Chat, empty", vec![]), ("Chat, answered", answered())];
    for (name, kind) in [
        (
            "Chat, plan used up",
            failed(
                HistoryFailureCause::ChatGptUsageLimit,
                DeliveryProof::NotAccepted,
            ),
        ),
        (
            "Chat, sign in again",
            failed(
                HistoryFailureCause::ChatGptSignIn,
                DeliveryProof::NotAccepted,
            ),
        ),
        (
            "Chat, key refused",
            failed(
                HistoryFailureCause::AnthropicKeyRejected,
                DeliveryProof::NotAccepted,
            ),
        ),
        (
            "Chat, no credit",
            failed(
                HistoryFailureCause::AnthropicCredit,
                DeliveryProof::NotAccepted,
            ),
        ),
        (
            "Chat, Claude Code signed out",
            failed(
                HistoryFailureCause::ClaudeCodeSignedOut,
                DeliveryProof::NotSent,
            ),
        ),
        (
            "Chat, retention",
            failed(
                HistoryFailureCause::AnthropicRetention,
                DeliveryProof::NotAccepted,
            ),
        ),
        (
            "Chat, refused",
            failed(HistoryFailureCause::Refused, DeliveryProof::NotSent),
        ),
        (
            "Chat, broke off",
            failed(HistoryFailureCause::Refused, DeliveryProof::PartialAnswer),
        ),
        ("Chat, delivery unknown", PageEventKind::FailedUser),
        (
            "Chat, asked again",
            PageEventKind::Repeated {
                how: RepeatHow::AskAgain,
                failure: None,
                screen: None,
            },
        ),
        (
            "Chat, failed local",
            PageEventKind::FailedLocal { failure: None },
        ),
    ] {
        pages.push((name, vec![(kind, ASKED)]));
    }
    for (name, kind) in [
        ("Chat, task deleted", PageEventKind::TaskDeleted),
        ("Chat, turns left out", PageEventKind::TurnsLeftOut),
        (
            "Chat, task stopped",
            PageEventKind::TaskStopped {
                thread: ThreadId(4),
                run: RunId(5),
            },
        ),
        (
            "Chat, tool call",
            PageEventKind::ToolCall {
                call: 1,
                tool: Tool::SearchHistory,
                outcome: CallOutcome::Error,
            },
        ),
        (
            "Chat, no visual",
            PageEventKind::NoVisual {
                scene: kumochi_protocol::message::SceneId(3),
            },
        ),
        (
            "Chat, model changed",
            PageEventKind::ModelChanged {
                choice: Some(ModelChoice {
                    model: ModelSlug::new("gpt-6.2-astra").expect("slug"),
                    effort: Effort::XHigh,
                    connection: ConnectionKind::ChatGpt,
                }),
            },
        ),
    ] {
        let mut page = answered();
        page.push((kind, ""));
        pages.push((name, page));
    }
    for (name, events) in pages {
        let events: Vec<(PageEventKind, String)> = events
            .into_iter()
            .map(|(kind, text)| (kind, text.to_owned()))
            .collect();
        sweep(&mut found, name, None, || {
            let events = events.clone();
            on_chat(
                move || {
                    chat(
                        &events
                            .iter()
                            .map(|(k, t)| (k.clone(), t.as_str()))
                            .collect::<Vec<_>>(),
                    )
                },
                online(),
            )
        });
    }
    sweep(&mut found, "Chat, no model", None, || {
        on_chat(
            || {
                let chat = chat(&[]);
                chat.set_connected(Connected::Nothing);
                chat
            },
            online(),
        )
    });
    found.done("chat");
}

#[test]
fn every_state_of_the_message_box_fits() {
    let mut found = Found(Vec::new());
    let states: [(&str, fn(&mut Composer)); 6] = [
        ("Box, offline", |c| c.online = false),
        ("Box, working", |c| c.working = true),
        ("Box, asks to stop a task", |c| {
            c.asking = Some(Asking {
                task: Some(LONG_TITLE.into()),
                offer: None,
            });
        }),
        ("Box, unsent kept", |c| {
            c.held = Some(kumochi_shell_core::custody::Why::NotSent)
        }),
        ("Box, delivery unknown", |c| {
            c.held = Some(kumochi_shell_core::custody::Why::DeliveryUnknown)
        }),
        ("Box, long model name", |c| {
            c.chip.model = ModelShown::Model {
                name: "Claude Opus 5.6 with extended thinking".into(),
                effort: Some(Effort::XHigh),
            };
        }),
    ];
    for (name, change) in states {
        for draft in [false, true] {
            let name = if draft {
                format!("{name}, six lines typed")
            } else {
                name.to_owned()
            };
            sweep(&mut found, &name, None, || {
                let mut composer = online();
                change(&mut composer);
                let mut scene = on_chat(|| chat(&[(PageEventKind::User, ASKED)]), composer);
                if draft {
                    scene.after = Some(Box::new(|state: ViewState| {
                        state
                            .editors()
                            .took_for_tests("one\ntwo\nthree\nfour\nfive\nsix");
                    }));
                }
                scene
            });
        }
    }
    found.done("box");
}

const SHOWN_MS: i64 = 1_800_000_000_000;

fn card(id: u64, title: &str, line: Option<CardLine>, pending: Pending) -> Card {
    Card {
        id: ThreadId(id),
        title: title.into(),
        line,
        moved_ms: SHOWN_MS - 7_200_000,
        pending,
    }
}

fn cards(pending: Pending) -> Cards {
    let said = |words: &str| Some(CardLine::Said(words.into()));
    Cards {
        groups: vec![
            (
                Group::NeedsYou,
                vec![card(
                    2,
                    LONG_TITLE,
                    said("Which dates work for everyone?"),
                    Pending::None,
                )],
            ),
            (
                Group::Working,
                vec![card(
                    3,
                    "Pricing notes",
                    Some(CardLine::Phase(Phase::Answering)),
                    Pending::None,
                )],
            ),
            (
                Group::Done,
                vec![card(
                    4,
                    "Clouds deck",
                    said("Here are your slides, with notes"),
                    pending,
                )],
            ),
            (
                Group::Earlier,
                vec![card(5, "Blog outline", None, Pending::None)],
            ),
        ],
        tally: Tally {
            needs_you: 1,
            working: 1,
            done: 1,
            earlier: 1,
            sleeping: 2,
            ..Tally::default()
        },
        counts: Some(kumochi_protocol::message::TaskCounts {
            needs_you: 1,
            sleeping: 2,
        }),
        list: List::Ready,
        hidden: 2,
        shown_ms: SHOWN_MS,
        assistant: "Kumo".into(),
        ..Cards::default()
    }
}

fn on_tasks(cards: Cards, open: bool, after: Option<Box<dyn FnOnce(ViewState)>>) -> Scene {
    Scene {
        make: Box::new(move || {
            let task = chat(&[(PageEventKind::User, ASKED)]);
            let state = if open {
                ViewState::with_chat(Conversation::new(task), None)
            } else {
                ViewState::new()
            };
            let mut composer = online();
            if let Opened::Task { id, .. } = &cards.open {
                composer.slot = composer
                    .slot
                    .map(|(_, pane)| (kumochi_shell_core::custody::SlotKey::Task(*id), pane));
            }
            state.composer(composer);
            state.show_tasks(cards);
            (state, Some(settings(signed_out())))
        }),
        land: Landing::Tab(Tab::Tasks),
        after,
    }
}

fn opened(title: &str, stopped: Option<Stopped>) -> Cards {
    Cards {
        open: Opened::Task {
            id: ThreadId(4),
            title: title.into(),
            group: Some(Group::Done),
            stopped,
        },
        ..cards(Pending::None)
    }
}

#[test]
fn the_tasks_page_and_a_task_fit() {
    let mut found = Found(Vec::new());
    let answering = || -> Option<Box<dyn FnOnce(ViewState)>> {
        Some(Box::new(|state: ViewState| {
            state.tasks().answering.set(Some(ThreadId(2)))
        }))
    };
    sweep(&mut found, "Tasks", None, || {
        on_tasks(cards(Pending::None), false, None)
    });
    sweep(&mut found, "Tasks, none", None, || {
        on_tasks(
            Cards {
                list: List::Ready,
                ..Cards::default()
            },
            false,
            None,
        )
    });
    sweep(&mut found, "Tasks, offline", None, || {
        on_tasks(Cards::default(), false, None)
    });
    sweep(&mut found, "Tasks, delete refused", None, || {
        on_tasks(cards(Pending::DeleteFailed), false, None)
    });
    sweep(&mut found, "Tasks, replying", None, || {
        on_tasks(cards(Pending::None), false, answering())
    });
    sweep(&mut found, "Tasks, reply asks to stop a task", None, || {
        on_tasks(
            Cards {
                asking: Some(CardQuestion {
                    thread: ThreadId(2),
                    working: Some("Pricing notes".into()),
                }),
                ..cards(Pending::None)
            },
            false,
            answering(),
        )
    });
    sweep(&mut found, "New task", None, || {
        on_tasks(
            Cards {
                open: Opened::New,
                ..cards(Pending::None)
            },
            false,
            None,
        )
    });
    for (name, title) in [("Task", "Clouds deck"), ("Task, long name", LONG_TITLE)] {
        sweep(&mut found, name, None, move || {
            on_tasks(opened(title, None), true, None)
        });
    }
    sweep(&mut found, "Task, stopped", None, || {
        let by = StoppedBy::Task(LONG_TITLE.into());
        on_tasks(
            opened(
                "Clouds deck",
                Some(Stopped {
                    run: RunId(5),
                    by,
                    refused: Some(Text::TurnUnsentKept),
                }),
            ),
            true,
            None,
        )
    });
    sweep(&mut found, "Task, renaming", None, || {
        on_tasks(
            opened("Clouds deck", None),
            true,
            Some(Box::new(|state: ViewState| {
                state.tasks().name.set("Clouds deck".into());
                state
                    .tasks()
                    .renaming
                    .set(Some((ThreadId(4), Some(Text::RenameEmpty))));
            })),
        )
    });
    sweep(
        &mut found,
        "Delete task question",
        Some("Delete…"),
        || on_tasks(opened("Clouds deck", None), true, None),
    );
    found.done("tasks");
}

/// The providers' rows after these events.
fn rows(events: Vec<LinkEvent>) -> Projection {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.admit_key_paste();
    model.open(Surface::Settings, |_| false);
    for event in events {
        model.receive(&event, now, |_| false);
    }
    Projection {
        rows: model.rows(now),
        repo_choices: model.repo_choices(),
        challenge: model.device_challenge(now).map(|(code, expires)| {
            crate::platform::shell::connections::Challenge {
                code: code.clone(),
                expires,
            }
        }),
        ..Projection::default()
    }
}

fn events(
    view: AccountView,
    anthropic: KeyView,
    claude_code: ClaudeCodeView,
    github: GitHubView,
) -> Vec<LinkEvent> {
    vec![
        LinkEvent::Account {
            generation: 1,
            view,
        },
        LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic,
                anthropic_revision: Some(1),
                claude_code,
            },
        },
        LinkEvent::GitHub {
            generation: 1,
            view: github,
            received_at: Instant::now(),
        },
    ]
}

fn signed_out() -> Projection {
    rows(events(
        AccountView::SignedOut {
            revocation_unconfirmed: false,
        },
        KeyView::Missing,
        ClaudeCodeView::NotFound,
        GitHubView::SignedOut { cleanup: None },
    ))
}

fn settings(connections: Projection) -> Settings {
    let settings = super::large_text_tests::settings();
    settings.connections.set(connections);
    settings
}

fn on_settings(section: Section, connections: fn() -> Projection) -> Scene {
    Scene {
        make: Box::new(move || (ViewState::new(), Some(settings(connections())))),
        land: Landing::Settings(SettingsTarget::Section(section)),
        after: None,
    }
}

fn signed_in() -> Projection {
    rows(events(
        AccountView::SignedIn {
            email: Some(
                AccountEmail::new("alexandria.montgomery-fitzgerald@longcompanyname.example")
                    .expect("email"),
            ),
            plan: PlanState::Declined,
            recovery: None,
        },
        KeyView::Rejected(KeyRejection::WorkspaceRequired),
        ClaudeCodeView::CleanupPending,
        GitHubView::AwaitingUser {
            user_code: UserCode::new("ABCD-1234").expect("code"),
            expires_in_s: 600,
        },
    ))
}

fn connected() -> Projection {
    let repo = |name: &str| kumochi_protocol::message::RepoName::new(name).expect("repository");
    rows(events(
        AccountView::SignedIn {
            email: None,
            plan: PlanState::Enabled,
            recovery: None,
        },
        KeyView::Ready,
        ClaudeCodeView::NotFound,
        GitHubView::Connected {
            login: GitHubLogin::new("example").expect("login"),
            repos: kumochi_scene::text::Bounded::new(vec![
                repo("example/a-repository-with-a-really-long-name-in-it"),
                repo("example/notes"),
            ])
            .expect("two repositories"),
            truncated: false,
            default: Some(repo("example/a-repository-with-a-really-long-name-in-it")),
        },
    ))
}

#[test]
fn every_settings_section_and_question_fits() {
    let mut found = Found(Vec::new());
    for other in [false, true] {
        for (section, name) in super::large_text_tests::SECTIONS {
            super::large_text_tests::SHOWN.set((section, other && section != Section::Models));
            let name = if other {
                format!("Settings {name}, other form")
            } else {
                format!("Settings {name}")
            };
            if other && section == Section::Models {
                continue;
            }
            sweep(&mut found, &name, None, || on_settings(section, signed_out));
        }
    }
    super::large_text_tests::SHOWN.set((Section::General, false));
    sweep(&mut found, "Settings Connections, attention", None, || {
        on_settings(Section::Connections, signed_in)
    });
    sweep(&mut found, "Settings Connections, connected", None, || {
        on_settings(Section::Connections, connected)
    });
    sweep(&mut found, "Clear question", Some("Clear…"), || {
        on_settings(Section::Privacy, signed_out)
    });
    sweep(&mut found, "Erase question", Some("Delete…"), || {
        on_settings(Section::Privacy, signed_out)
    });
    sweep(
        &mut found,
        "Disconnect question",
        Some("Disconnect"),
        || on_settings(Section::Connections, connected),
    );
    found.done("settings");
}

#[test]
fn every_page_of_the_app_window_fits() {
    use crate::platform::app::tests::{
        MountedScrollForm, SCROLL_FORM, ScrollForm, WELCOME_ART_STEP, WelcomeArtPage,
    };
    let mut found = Found(Vec::new());
    for scale in SCALES {
        for rtl in [false, true] {
            let (_, root) = dock([2560, 1392], 1.0);
            for (place, extent) in [
                ("smallest window", [360.0, 320.0]),
                ("window", [440.0, 620.0]),
            ] {
                for step in [
                    Welcome::Greeting,
                    Welcome::YourName,
                    Welcome::Language,
                    Welcome::Connect,
                    Welcome::Permissions,
                    Welcome::Voice,
                    Welcome::Shortcut,
                    Welcome::Ready,
                ] {
                    let mount = |culls| {
                        WELCOME_ART_STEP.set(step);
                        Shown::mount::<WelcomeArtPage>((extent, root), scale, rtl, culls)
                    };
                    let mut shown = mount(false);
                    let mut faults = shown.audit(scale, false);
                    faults.extend(missing(&shown, mount(true)));
                    found.note(&format!("Welcome {step:?}"), place, scale, rtl, faults);
                }
            }
            for form in [ScrollForm::Maintenance, ScrollForm::EraseRefused] {
                SCROLL_FORM.set(form);
                let mut shown =
                    Shown::mount::<MountedScrollForm>(([520.0, 480.0], root), scale, rtl, false);
                let faults = shown.audit(scale, false);
                found.note(
                    &format!("{form:?} page"),
                    "smallest window",
                    scale,
                    rtl,
                    faults,
                );
            }
        }
    }
    found.done("app");
}

#[test]
fn the_questions_with_their_own_windows_fit() {
    use crate::platform::grant_helper::tests::{Panel as Helper, give};
    use crate::platform::quit_question::tests::Asked;
    let mut found = Found(Vec::new());
    let (_, root) = dock([2560, 1392], 1.0);
    for scale in SCALES {
        for rtl in [false, true] {
            let mut shown = Shown::mount::<Asked>(([380.0, 272.0], root), scale, rtl, false);
            let faults = shown.audit(scale, true);
            found.note("Quit question", "its window", scale, rtl, faults);
            for (name, tile) in [("Grant helper", false), ("Grant helper, tile", true)] {
                let mut shown = Shown::mount::<Helper>((give(tile), root), scale, rtl, false);
                let faults = shown.audit(scale, false);
                found.note(name, "its window", scale, rtl, faults);
            }
        }
    }
    found.done("windows");
}

#[test]
fn the_issue_card_and_its_question_fit() {
    use crate::platform::shell::tests::issues::{FileIssue, OFFER, offered, shown};
    use kumochi_protocol::message::{ActionState, FailReason, LookupResult};
    let mut found = Found(Vec::new());
    for scale in SCALES {
        for (place, extents) in docks() {
            for rtl in [false, true] {
                OFFER.set(Some(offered().0));
                let mut open = Shown::mount::<FileIssue>(extents, scale, rtl, false).question();
                let faults = open.audit(scale, true);
                found.note("File issue question", place, scale, rtl, faults);
                for (name, state) in [
                    ("Issue card, draft", ActionState::Draft),
                    (
                        "Issue card, not filed",
                        ActionState::Failed(FailReason::PreflightFailed),
                    ),
                    (
                        "Issue card, unknown",
                        ActionState::Unknown {
                            lookup: LookupResult::Several,
                            maybe_duplicate: true,
                        },
                    ),
                ] {
                    let make = |culls| {
                        OFFER.set(Some(shown(state.clone())));
                        Shown::mount::<FileIssue>(extents, scale, rtl, culls)
                    };
                    let mut card = make(false);
                    let faults = card.audit(scale, false);
                    found.note(name, place, scale, rtl, faults);
                }
            }
        }
    }
    found.done("issue");
}

#[test]
fn the_drawing_choices_fit() {
    use super::dismiss::tests::MountedPicker;
    let mut found = Found(Vec::new());
    for scale in SCALES {
        for (place, extents) in docks() {
            for rtl in [false, true] {
                let mount =
                    |culls| Shown::mount::<MountedPicker<true, 11>>(extents, scale, rtl, culls);
                let mut shown = mount(false);
                let mut faults = shown.audit(scale, false);
                faults.extend(missing(&shown, mount(true)));
                found.note("Dismiss drawings", place, scale, rtl, faults);
            }
        }
    }
    found.done("dismiss");
}

/// The model picker over the smallest pop-out, whose size limits read the dock's window. Windows
/// and the Mac draw it past its window, anywhere on the display; `in the window` is where it goes
/// without that.
#[test]
fn the_model_picker_fits_over_the_smallest_popout() {
    let mut found = Found(Vec::new());
    let rect = |[x, y, width, height]: [f32; 4]| {
        Bounds::new(Point::new(px(x), px(y)), size(px(width), px(height)))
    };
    let extent = [520.0, 480.0];
    let (_, root) = dock([2560, 1392], 1.0);
    for scale in SCALES {
        for rtl in [false, true] {
            for (place, room) in [
                ("in the window", None),
                ("1440p at 100%", Some([-1020.0, -456.0, 2560.0, 1392.0])),
                ("1080p at 200%", Some([-220.0, -6.0, 960.0, 492.0])),
                ("720p at 200%", Some([-60.0, 0.0, 640.0, 312.0])),
            ] {
                SCENE.set(Some(on_chat(|| chat(&[(PageEventKind::User, ASKED)]), {
                    let mut composer = online();
                    composer.chip.picker = Some(super::large_text_tests::open_picker());
                    composer
                })));
                let mut shown = Shown::mount::<Window>((extent, root), scale, rtl, false);
                let window = shown.top.expect("the pop-out");
                shown.core.set_root_overlay_area(window, room.map(rect));
                shown.settle();
                let tree = Tree::of(&shown.items);
                let search = catalog().get(Text::ModelSearch);
                let field = *tree
                    .inputs
                    .iter()
                    .find(|id| {
                        tree.props
                            .get(id)
                            .is_some_and(|p| p.accessibility.label.as_deref() == Some(&*search))
                    })
                    .expect("the open picker's search");
                let card = tree.around(field).next().expect("its card");
                let at = shown.bounds(card).expect("the card shows");
                let room = rect(room.unwrap_or([0.0, 0.0, extent[0], extent[1]]));
                shown.over = Some((card, room));
                let mut faults = shown.audit(scale, false);
                if !within(at, room) {
                    faults.push(("cut", format!("the picker {at:?} leaves its room")));
                }
                found.note("Model picker", place, scale, rtl, faults);
            }
        }
    }
    found.done("picker");
}
