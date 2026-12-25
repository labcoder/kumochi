use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::kumo::{Body, Facts};
use nsh_core::access::{Access, Capabilities};
use nsh_core::desktop::{
    DesktopCommand, Display as Screen, DisplayId, WindowEvent, WindowPointerEvents, WindowState,
};
use nsh_core::element::{Environment, Root, point, px, size};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os as System;
use nsh_core::time::Clock;
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
};

use super::super::away::tests::PLACED as HIS;
use super::super::tests::{FACTS, PULL, Peek, open as peek};
use super::*;
use crate::platform::app::app_capabilities;
use crate::platform::shell::pointer::PullInput;
use crate::platform::shell::pull::Origin;
use crate::platform::shell::seat::Perched;

thread_local! {
    /// The displays there are, none by default, so no other mounted test meets a sheet.
    pub(crate) static DISPLAYS: RefCell<Vec<(PhysicalRect, f32)>> = const { RefCell::new(Vec::new()) };
    /// Every frame a sheet was sent to.
    static PLACED: RefCell<Vec<[i32; 4]>> = const { RefCell::new(Vec::new()) };
    /// Whether the system refuses to move it.
    static REFUSED: Cell<bool> = const { Cell::new(false) };
    /// How many frames were asked for to fade what is out.
    pub(super) static ASKED: Cell<usize> = const { Cell::new(0) };
    /// The input the next step hands the pull.
    static INPUT: Cell<Option<PullInput>> = const { Cell::new(None) };
}

pub(crate) fn display_at(point: PhysicalPoint) -> Option<(PhysicalRect, f32)> {
    DISPLAYS.with_borrow(|all| all.iter().copied().find(|(rect, _)| rect.contains(point)))
}

/// The sheet sent to `frame`, and whether it got there.
pub(super) fn placed(frame: [i32; 4]) -> bool {
    PLACED.with_borrow_mut(|placed| placed.push(frame));
    !REFUSED.get()
}

/// A display around the peek at another origin and scale than the dock's, so a puff that skips
/// either lands somewhere else.
const DISPLAY: (PhysicalRect, f32) = (
    PhysicalRect {
        origin: [-200, -100],
        size: [1840, 1100],
    },
    2.0,
);

/// The display every window here is on.
const SHEET_ON: DisplayId = DisplayId(7);

/// The pointer's place on `DISPLAY`, in its sheet's points.
fn on_sheet([x, y]: [i32; 2]) -> [f64; 2] {
    [f64::from(x + 200) / 2.0, f64::from(y + 100) / 2.0]
}

type Act = fn(&KumoPull, Instant);

/// A puff's box: its centre on the sheet, its alpha, and whether it is drawn.
type Slot = ([f64; 2], f32, bool);

/// The desktop as the renderer has it: which windows are open and where the puffs are drawn.
struct Desktop {
    core: Core<ApproxTextEngine>,
    clock: Clock,
    /// Each open window's name and node.
    windows: Vec<(String, NodeId)>,
    /// Each shader layer's words.
    layers: HashMap<NodeId, Vec<f32>>,
    parents: HashMap<NodeId, NodeId>,
    frames: HashMap<NodeId, [f32; 4]>,
    /// The views that draw nothing, whatever is in them.
    clear: Vec<NodeId>,
    /// How many times a puff's layer that showed nothing was sent nothing again.
    wasted: usize,
    /// Each puff's layer, in the order they came.
    slots: Vec<NodeId>,
    /// Which of them were drawn since this was last taken.
    changed: [bool; 3],
    /// How long a frame lasts.
    frame: Duration,
}

impl Desktop {
    fn mounted(clock: Clock, motion: Motion, declared: Capabilities) -> Self {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_environment(Environment {
            os: System::MacOs,
            reduce_motion: motion == Motion::Reduced,
            ..Environment::default()
        });
        core.set_access(Arc::new(Access {
            declared,
            ..Access::default()
        }));
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Peek>(|| ()));
        Self {
            core,
            clock,
            windows: Vec::new(),
            layers: HashMap::new(),
            parents: HashMap::new(),
            frames: HashMap::new(),
            clear: Vec::new(),
            wasted: 0,
            slots: Vec::new(),
            changed: [false; 3],
            frame: Duration::from_nanos(16_666_667),
        }
    }

    /// Runs at `hertz` from here. His display says it is `told`, and the primary 60.
    fn refreshes(&mut self, hertz: f32, told: Option<f32>) {
        self.frame = Duration::from_secs_f32(hertz.recip());
        let mut his = Screen::default();
        his.id = SHEET_ON;
        his.refresh_rate = told;
        let mut primary = Screen::default();
        primary.primary = true;
        primary.refresh_rate = Some(60.0);
        self.core.set_displays(vec![primary, his].into());
    }

    fn run(&mut self, frames: u32) {
        for _ in 0..frames {
            let at = self.clock.now() + self.frame;
            self.clock.advance_to(at);
            if self.core.wants_frame() {
                self.core.run_frame(at);
            }
            self.core.run_component_tasks();
            self.settle();
        }
    }

    fn settle(&mut self) {
        loop {
            while let Some(batch) = self.core.commit() {
                self.mount(batch.items);
            }
            let tasks = self.core.take_main_thread_tasks();
            if tasks.is_empty() {
                return;
            }
            for task in tasks {
                task.run();
            }
            self.core.run_component_tasks();
        }
    }

    fn mount(&mut self, items: Vec<MountItem>) {
        for item in items {
            match item {
                MountItem::Insert { parent, child, .. } => {
                    self.parents.insert(child, parent);
                }
                MountItem::Frame { id, frame } => {
                    let at = [frame.origin.x.0, frame.origin.y.0];
                    let size = [frame.size.width.0, frame.size.height.0];
                    self.frames.insert(id, [at[0], at[1], size[0], size[1]]);
                }
                MountItem::ViewStyle { id, style } => {
                    self.clear.retain(|node| *node != id);
                    if style.opacity <= 0.0 {
                        self.clear.push(id);
                    }
                }
                MountItem::Shader {
                    id,
                    layer: Some(layer),
                } => {
                    let words = layer.uniforms.iter().map(|word| f32::from_bits(*word));
                    let words = words.collect::<Vec<_>>();
                    let puff = words[34].to_bits() == 1.0_f32.to_bits();
                    let nothing = puff && words[43] <= 0.0;
                    if puff && !self.slots.contains(&id) {
                        self.slots.push(id);
                    }
                    if let Some(slot) = self.slots.iter().position(|slot| *slot == id) {
                        self.changed[slot] = true;
                    }
                    let was = self.layers.insert(id, words);
                    self.wasted += usize::from(nothing && was.is_some_and(|was| was[43] <= 0.0));
                    if let Some(payload) = self.core.shader_first_frame(id, layer.source_revision) {
                        self.core.component_event(id, EventKind::Ready, &payload);
                    }
                }
                MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } => {
                    let DesktopCommand::OpenWindow(open) = *command else {
                        continue;
                    };
                    if open.options.id == "kumo-puffs" {
                        let got = &open.options.attributes;
                        assert_eq!((got.focusable, got.activate), (Some(false), Some(false)));
                        assert_eq!(got.transparent, Some(true));
                        assert_eq!(got.pointer_events, Some(WindowPointerEvents::None));
                    }
                    self.windows.push((open.options.id.clone(), id));
                }
                MountItem::Delete { id } => {
                    self.layers.remove(&id);
                    self.slots.retain(|slot| *slot != id);
                    self.windows.retain(|(_, node)| *node != id);
                }
                _ => {}
            }
        }
    }

    fn open(&self, name: &str) -> usize {
        self.windows.iter().filter(|(id, _)| id == name).count()
    }

    /// The system reports the window `name` on screen, `width` points wide.
    fn shown(&mut self, name: &str, width: f32) {
        let mut state = WindowState::default();
        state.visible = true;
        state.display = Some(SHEET_ON);
        state.content_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(550.0)));
        self.report(name, state);
    }

    /// The system reports it still open and no longer on screen.
    fn hidden(&mut self, name: &str) {
        self.report(name, WindowState::default());
    }

    fn report(&mut self, name: &str, state: WindowState) {
        let (_, id) = *self
            .windows
            .iter()
            .find(|(id, _)| id == name)
            .expect("an open window");
        self.core.component_event(
            id,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
        );
        self.settle();
    }

    /// Which layer draws his body, of the peek's and his own window's.
    fn shows_him(&self) -> Option<NodeId> {
        let mut his = self.layers.iter().filter(|(_, words)| words[32] > -1e4);
        his.next().map(|(id, _)| *id)
    }

    /// How many puffs have a layer to draw in, showing or not.
    fn mounted_puffs(&self) -> usize {
        // A puff's unit is one point to a body unit; Kumo's own is many.
        let one = |words: &&Vec<f32>| words[34].to_bits() == 1.0_f32.to_bits();
        self.layers.values().filter(one).count()
    }

    /// Each puff that shows: its centre on the sheet, and its alpha.
    fn puffs(&self) -> Vec<([f64; 2], f32)> {
        let mut puffs = self.boxes();
        puffs.retain(|(_, alpha)| *alpha > 0.0);
        puffs
    }

    /// The box of the puff in `slot`.
    fn slot(&self, slot: usize) -> Option<Slot> {
        let layer = *self.slots.get(slot)?;
        let mut at = BOX_POINTS.map(|side| side / 2.0);
        let (mut node, mut drawn) = (Some(layer), true);
        while let Some(id) = node {
            if let Some([x, y, ..]) = self.frames.get(&id) {
                at = [at[0] + x, at[1] + y];
            }
            drawn &= !self.clear.contains(&id);
            node = self.parents.get(&id).copied();
        }
        Some((at.map(f64::from), self.layers.get(&layer)?[43], drawn))
    }

    /// The box of each mounted puff, showing or not: its centre on the sheet, and its alpha.
    fn boxes(&self) -> Vec<([f64; 2], f32)> {
        self.layers
            .iter()
            // A puff's unit is one point to a body unit; Kumo's own is many.
            .filter(|(_, words)| words[34].to_bits() == 1.0_f32.to_bits())
            .map(|(layer, words)| {
                // Each frame is placed in its parent's.
                let mut at = BOX_POINTS.map(|side| side / 2.0);
                let mut node = Some(*layer);
                while let Some(id) = node {
                    if let Some([x, y, ..]) = self.frames.get(&id) {
                        at = [at[0] + x, at[1] + y];
                    }
                    node = self.parents.get(&id).copied();
                }
                (at.map(f64::from), words[43] * 0.94)
            })
            .collect()
    }
}

/// A pull held by the peek's mounted Kumo, its pointer moved by `to`.
struct Held {
    desktop: Desktop,
    pulls: KumoPull,
    tell: async_channel::Sender<Act>,
    _time: nsh_core::time::ClockGuard,
}

impl Held {
    /// With his own window up and showing him, which the sheet waits for.
    fn new(motion: Motion, displays: &[(PhysicalRect, f32)]) -> Self {
        let mut held = Self::declaring(app_capabilities(), motion, displays);
        held.desktop.shown("kumo", 400.0);
        held.desktop.run(3);
        held
    }

    /// Before the system has shown his window, in an app that may open only what `declared` grants.
    fn declaring(declared: Capabilities, motion: Motion, displays: &[(PhysicalRect, f32)]) -> Self {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        DISPLAYS.replace(displays.to_vec());
        PLACED.take();
        REFUSED.set(false);
        let pulls = KumoPull::enabled();
        pulls.placed(Some(peek(Position::TopCenter, 1.0)), clock.now());
        assert!(pulls.grab(7, Origin::Dock, [720, 60], clock.now()));
        let (tell, inputs) = async_channel::unbounded::<Act>();
        PULL.replace(Some((pulls.clone(), inputs)));
        let mut desktop = Desktop::mounted(clock, motion, declared);
        desktop.run(3);
        Self {
            desktop,
            pulls,
            tell,
            _time: time,
        }
    }

    fn step(&mut self, input: PullInput, frames: u32) {
        INPUT.set(Some(input));
        self.tell
            .try_send(|pulls, at| pulls.step(INPUT.take().expect("one input"), at))
            .expect("pumped");
        self.desktop.run(frames);
    }

    /// Moves the pointer right from `x` in strides that each earn a puff, and returns where it is.
    fn carry(&mut self, mut x: i32) -> [i32; 2] {
        for _ in 0..8 {
            x += 60;
            self.step(PullInput::Move([x, 400]), 4);
        }
        [x, 400]
    }

    /// How many boxes went to a new puff since the frame before last, whose words are on screen by now
    /// in the box as it is. `before` is the last two frames.
    fn boxes_reused(&self, before: &mut [[Option<Slot>; 3]; 2]) -> usize {
        let now = [0, 1, 2].map(|slot| self.desktop.slot(slot));
        let mut reused = 0;
        for (now, before) in now.into_iter().zip(before[0]) {
            let (Some((at, alpha, drawn)), Some((was, shows, _))) = (now, before) else {
                continue;
            };
            let moved = (at[0] - was[0]).hypot(at[1] - was[1]);
            if shows > 0.0 && moved > 12.0 {
                reused += 1;
                assert!(!drawn, "{shows} moved {moved}");
            } else if shows > 0.0 {
                assert!(drawn, "its own picture is late");
            }
            assert!(drawn || alpha > 0.0, "hidden with nothing to come");
        }
        *before = [before[1], now];
        reused
    }

    fn sheet_shown(&mut self) {
        self.desktop.shown("kumo-puffs", 920.0);
        self.desktop.run(1);
    }
}

/// Opening either window is most of a frame's work. Mutations: open the sheet with his window; open
/// it in the frame that first shows him there.
#[test]
fn the_sheet_opens_after_the_frame_that_shows_him_in_his_window() {
    let mut held = Held::declaring(app_capabilities(), Motion::Full, &[DISPLAY]);
    let at = held.carry(300);
    let open = |held: &Held| ["kumo", "kumo-puffs"].map(|name| held.desktop.open(name));
    assert_eq!(open(&held), [1, 0], "his window isn't up yet");
    let peek = held.desktop.shows_him();
    held.desktop.shown("kumo", 400.0);
    let mut handed = None;
    let mut opened = None;
    for frame in 0..10 {
        if handed.is_none() && held.desktop.shows_him() != peek {
            handed = Some(frame);
        }
        if opened.is_none() && open(&held) == [1, 1] {
            opened = Some(frame);
        }
        held.desktop.run(1);
    }
    assert_eq!(opened, handed.map(|frame| frame + 1), "after {handed:?}");
    held.sheet_shown();
    held.carry(at[0]);
    assert_ne!(held.desktop.puffs(), []);
}

/// Mutation: let the wait for the frame after go on once his window has gone.
#[test]
fn a_window_gone_before_the_sheet_opens_takes_the_sheet_s_turn_with_it() {
    let mut waiting = 0;
    for frames in 0..6 {
        let mut held = Held::declaring(app_capabilities(), Motion::Full, &[DISPLAY]);
        held.carry(300);
        let peek = held.desktop.shows_him();
        held.desktop.shown("kumo", 400.0);
        held.desktop.run(frames);
        if held.desktop.open("kumo-puffs") == 1 {
            break;
        }
        waiting += u32::from(held.desktop.shows_him() != peek);
        held.desktop.hidden("kumo");
        held.desktop.run(10);
        assert_eq!(held.desktop.open("kumo-puffs"), 0, "gone after {frames}");
    }
    assert_eq!(waiting, 1, "the one frame between the two windows");
}

/// Opening the sheet, moving it into place and a puff's first draw are each a long part of a frame.
/// Mutations: mount the three with the sheet; mount them all once it is in place; mount one in the
/// frame that places it.
#[test]
fn the_puffs_come_one_a_frame_once_the_sheet_is_in_place() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.desktop.run(10);
    assert_eq!(held.desktop.open("kumo-puffs"), 1);
    assert_eq!(held.desktop.mounted_puffs(), 0, "not in place yet");
    held.desktop.shown("kumo-puffs", 920.0);
    assert_eq!(PLACED.with_borrow(Vec::len), 1);
    let mounted = [0; 5].map(|_| {
        let mounted = held.desktop.mounted_puffs();
        held.desktop.run(1);
        mounted
    });
    assert_eq!(mounted, [0, 1, 2, 3, 3]);
}

/// Mutation: keep a sheet that is in place once the last puff has gone.
#[test]
fn a_pull_that_ends_while_the_puffs_are_coming_leaves_none_behind() {
    let body = Body {
        floor: [700.0, 300.0],
        width: 32.0,
    };
    let ends = [
        PullInput::Up([360, 400]),
        PullInput::Escaped,
        PullInput::Lost,
        PullInput::Aborted,
        PullInput::Landed(Perched { revision: 1, body }),
    ];
    for end in ends {
        for frames in 0..5 {
            let mut held = Held::new(Motion::Full, &[DISPLAY]);
            held.step(PullInput::Move([300, 400]), 1);
            held.step(PullInput::Move([360, 400]), 1);
            held.desktop.shown("kumo-puffs", 920.0);
            held.desktop.run(frames);
            held.step(end, 90);
            assert_eq!(held.desktop.open("kumo-puffs"), 0, "{end:?} at {frames}");
            assert_eq!(held.desktop.mounted_puffs(), 0, "{end:?} at {frames}");
            assert!(!held.desktop.core.wants_frame(), "{end:?} at {frames}");
        }
    }
}

/// Mutation: bring the puffs in only by the first place the sheet was sent to.
#[test]
fn a_catch_or_another_display_does_not_stop_the_puffs_coming() {
    let [left, right] = [0, 1440].map(|x| {
        let origin = [x, 0];
        let size = [1440, 900];
        (PhysicalRect { origin, size }, 1.0)
    });
    for frames in 0..4 {
        let mut held = Held::new(Motion::Full, &[left, right]);
        held.step(PullInput::Move([300, 400]), 1);
        held.step(PullInput::Move([360, 400]), 1);
        held.desktop.shown("kumo-puffs", 1440.0);
        held.desktop.run(frames);
        held.step(PullInput::Up([360, 400]), 1);
        held.tell
            .try_send(|pulls, at| assert!(pulls.grab(8, Origin::Dock, [360, 400], at), "caught"))
            .expect("pumped");
        held.desktop.run(1);
        held.step(PullInput::Move([1600, 400]), 6);
        assert_eq!(held.desktop.mounted_puffs(), 3, "caught at {frames}");
        held.carry(1600);
        assert_ne!(held.desktop.puffs(), [], "caught at {frames}");
    }
}

/// Mutation: start the travel at the first move after the sheet opened.
#[test]
fn the_first_stride_after_the_sheet_opens_earns_a_puff() {
    let mut held = Held::declaring(app_capabilities(), Motion::Full, &[DISPLAY]);
    // At rest in the hand by then, so nothing but the opening itself can start it.
    held.desktop.run(60);
    held.desktop.shown("kumo", 400.0);
    held.desktop.run(4);
    held.sheet_shown();
    held.desktop.run(30);
    assert_eq!(held.desktop.puffs(), []);
    held.step(PullInput::Move([800, 60]), 4);
    assert_eq!(held.desktop.puffs().len(), 1);
}

/// Taken again while the sheet is still up, he gets a new window, and shows in the peek till it is
/// there. Mutations: earn puffs meanwhile; count the way he went meanwhile once it is.
#[test]
fn no_puff_is_earned_while_his_window_is_not_up() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.carry(300);
    assert_ne!(held.desktop.puffs(), []);
    held.step(PullInput::Aborted, 5);
    held.tell
        .try_send(|pulls, at| assert!(pulls.grab(8, Origin::Dock, [720, 60], at)))
        .expect("pumped");
    held.desktop.run(1);
    let mut left = held.desktop.puffs().len();
    assert!(left > 0, "what is out still fades");
    let mut x = 300;
    for _ in 0..32 {
        x += 60;
        held.step(PullInput::Move([x.min(1500), 400]), 1);
        let now = held.desktop.puffs().len();
        assert!(now <= left, "{now} after {left}");
        left = now;
    }
    assert_eq!(left, 0);
    assert_eq!(held.desktop.open("kumo-puffs"), 1, "kept for this pull");
    held.desktop.shown("kumo", 400.0);
    held.desktop.run(4);
    assert_eq!(held.desktop.puffs(), [], "he has not moved since");
    let [x, y] = held.carry(300);
    assert_ne!(held.desktop.puffs(), []);

    // Nor for how far he went while it was out of sight in the middle of a pull.
    held.desktop.hidden("kumo");
    held.step(PullInput::Move([x + 300, y]), 30);
    assert_eq!(held.desktop.puffs(), []);
    held.desktop.shown("kumo", 400.0);
    for _ in 0..6 {
        held.desktop.run(1);
        assert_eq!(held.desktop.puffs(), [], "he has not moved since");
    }
}

/// Mutations: leave the display's origin or scale out of a puff's place; size the sheet to his
/// window; draw before the sheet is placed; keep it once held still with nothing to show.
#[test]
fn puffs_follow_him_on_a_sheet_over_his_display() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    assert_eq!(held.desktop.open("kumo-puffs"), 1, "opened with the pull");
    let at = held.carry(300);
    assert_eq!(held.desktop.puffs(), [], "no window the system knows yet");
    assert!(PLACED.with_borrow(Vec::is_empty));

    held.sheet_shown();
    assert_eq!(PLACED.take(), [[-200, -100, 1840, 1100]]);
    let at = held.carry(at[0]);
    let puffs = held.desktop.puffs();
    assert!((1..=3).contains(&puffs.len()), "{puffs:?}");
    let [x, y] = on_sheet(at);
    for ([puff_x, puff_y], alpha) in puffs {
        assert!(
            puff_x < x - 10.0 && puff_x > x - 200.0,
            "behind him: {puff_x} by {x}"
        );
        assert!((puff_y - y).abs() < 25.0, "level with him: {puff_y} by {y}");
        assert!(alpha > 0.0 && alpha <= 0.861, "{alpha}");
    }

    held.desktop.run(60);
    assert_eq!(held.desktop.puffs(), [], "faded under a still grip");
    assert_eq!(held.desktop.open("kumo-puffs"), 1, "still in the hand");
    assert!(!held.desktop.core.wants_frame(), "nothing left to step");
    assert!(PLACED.with_borrow(Vec::is_empty), "moved once");
}

/// The renderer moves a box a frame or two before it shades it anew. Mutation: send the box of a puff
/// that is gone to the sheet's corner.
#[test]
fn the_box_of_a_puff_that_ends_stays_where_the_puff_was() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.carry(300);
    for frame in 0..30 {
        let boxes = held.desktop.boxes();
        assert_eq!(boxes.len(), 3);
        for ([x, y], _) in boxes {
            assert!(x > 100.0 && y > 100.0, "at {x}, {y} after {frame} frames");
        }
        held.desktop.run(1);
    }
    assert_eq!(held.desktop.puffs(), [], "all ended");
}

/// A slow hand leaves a puff or two at a time, and he blinks meanwhile. Mutation: send the empty
/// places each pose he takes.
#[test]
fn a_place_with_no_puff_in_it_is_left_alone() {
    FACTS.set(Facts::READY);
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.desktop.wasted = 0;
    let (mut most, mut open, mut shut) = (0, 0.0_f32, f32::MAX);
    for x in 0..400 {
        held.step(PullInput::Move([300 + 2 * x, 400]), 1);
        most = most.max(held.desktop.puffs().len());
        for words in held.desktop.layers.values() {
            (open, shut) = (open.max(words[7]), shut.min(words[7]));
        }
    }
    assert!((1..3).contains(&most), "{most} at once");
    assert!(shut < open / 2.0, "he blinks: {shut} of {open}");
    assert_eq!(held.desktop.wasted, 0);
}

/// One frame of a carry: which puffs were drawn in it, and which show after it.
type Drawn = ([bool; 3], [bool; 3]);

/// A carry back and forth at `hertz`, long enough for him to blink, and then let go. The pointer also
/// moves between some frames.
fn carried(hertz: f32, told: Option<f32>) -> Vec<Drawn> {
    FACTS.set(Facts::READY);
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.desktop.refreshes(hertz, told);
    held.sheet_shown();
    held.desktop.run(6);
    held.desktop.changed = [false; 3];
    let mut frames = Vec::new();
    let stride = 1500.0 / hertz;
    let mut x = 300.0;
    let count = hertz.round();
    let mut frame = 0.0;
    while frame < 6.0 * count {
        let away = (frame / (0.7 * count)) % 2.0 < 1.0;
        x += if away { stride } else { -stride };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a place on the display"
        )]
        let at = [x as i32, 400];
        if frame < 5.2 * count {
            if frame % 3.0 < 1.0 {
                held.step(PullInput::Move([at[0] - 1, 400]), 0);
                held.desktop.core.run_component_tasks();
                held.desktop.settle();
            }
            held.step(PullInput::Move(at), 1);
        } else if frame < 5.2 * count + 1.0 {
            held.step(PullInput::Up(at), 1);
        } else {
            held.desktop.run(1);
        }
        let shows = [0, 1, 2].map(|slot| {
            let layer = held.desktop.slots.get(slot);
            layer.is_some_and(|id| held.desktop.layers.get(id).is_some_and(|w| w[43] > 0.0))
        });
        frames.push((std::mem::take(&mut held.desktop.changed), shows));
        frame += 1.0;
    }
    frames
}

/// Frames can come slower than the sheet's display refreshes, beside one of another rate. Mutations: a
/// fixed count of turns; the primary display's rate; turns for a display that doesn't tell its own;
/// one light for the three; only the turn, however slowly frames come.
#[test]
fn the_puffs_take_turns_as_long_as_each_changes_48_times_a_second() {
    for (hertz, told, turns, together) in [
        (60.0, Some(60.0), 1, 3),
        (75.0, Some(75.0), 1, 3),
        (120.0, Some(120.0), 2, 2),
        (143.0, Some(143.0), 2, 2),
        (144.0, Some(144.0), 3, 1),
        (240.0, Some(240.0), 3, 1),
        (144.0, None, 1, 3),
        (100.0, Some(144.0), 2, 2),
        (60.0, Some(144.0), 1, 3),
    ] {
        let frames = carried(hertz, told);
        let mut since = [0; 3];
        let mut before = [false; 3];
        let (mut longest, mut most, mut all) = (0, 0, 0);
        for (drawn, shows) in frames {
            // First and last pictures come on top.
            let steady = [0, 1, 2].map(|i| before[i] && shows[i]);
            most = most.max((0..3).filter(|i| steady[*i] && drawn[*i]).count());
            all += usize::from(steady == [true; 3]);
            for i in 0..3 {
                since[i] = if drawn[i] { 0 } else { since[i] + 1 };
                if steady[i] {
                    longest = longest.max(since[i] + 1);
                }
            }
            before = shows;
        }
        assert!(all > 10, "all three show at {hertz}: {all}");
        let at = format!("at {hertz} of {told:?}");
        assert_eq!(longest, turns, "frames between two changes {at}");
        assert_eq!(most, together, "in one frame {at}");
    }
}

/// Mutation: wait for the turn after a missed frame.
#[test]
fn a_missed_frame_holds_up_one_change_at_most() {
    let start = Instant::now();
    let frame = Duration::from_secs_f32(144.0_f32.recip());
    let mut turns = Turns::default();
    let mut waits = Vec::new();
    for at in (0..60).filter(|at| *at != 30) {
        let now = start + frame * at;
        turns.advance(now, 3);
        for i in (0..3).filter(|i| turns.due[*i]) {
            if let Some(last) = turns.changed[i].replace(now) {
                waits.push((now - last).as_secs_f32() * 144.0);
            }
        }
    }
    let long = waits.iter().filter(|wait| **wait > 3.5).count();
    assert!(long <= 1, "{waits:?}");
    assert!(waits.iter().all(|wait| *wait < 4.5), "{waits:?}");
}

/// A hand at rest that moves on steps him between two frames, while his puffs still fade. Mutations:
/// give that step a turn of its own; let it change nothing.
#[test]
fn a_step_between_two_frames_goes_by_the_turn_of_the_first() {
    for late in [1, 4, 6].map(Duration::from_millis) {
        let mut held = Held::new(Motion::Full, &[DISPLAY]);
        held.desktop.refreshes(144.0, Some(144.0));
        held.sheet_shown();
        // By then only the pointer moves him, so a move between two frames steps him at once.
        held.desktop.run(144);
        let [x, y] = held.carry(300);
        assert_eq!(held.desktop.puffs().len(), 3);
        let whole = held.desktop.frame;
        let frame = |held: &mut Held, after| {
            held.desktop.changed = [false; 3];
            held.desktop.frame = after;
            held.desktop.run(1);
            std::mem::take(&mut held.desktop.changed)
        };
        let first = frame(&mut held, whole);
        let clock = held.desktop.clock.clone();
        clock.advance_to(clock.now() + late);
        held.step(PullInput::Move([x + 1, y]), 0);
        held.desktop.core.run_component_tasks();
        held.desktop.settle();
        let between = held.desktop.changed;
        let second = frame(&mut held, whole.saturating_sub(late));
        let third = frame(&mut held, whole);
        assert_eq!(between, first, "{late:?} after the first");
        let mut slots = [first, second, third].map(|slots| slots.iter().position(|drawn| *drawn));
        slots.sort_unstable();
        assert_eq!(
            slots,
            [Some(0), Some(1), Some(2)],
            "{late:?} after the first"
        );
    }
}

/// Mutations: ask for a frame in each step; ask for one with no puff out; let the wait end with the
/// pose that steps him.
#[test]
fn the_fade_asks_for_each_frame_once_however_often_he_is_stepped() {
    for hertz in [60.0, 144.0] {
        let mut held = Held::new(Motion::Full, &[DISPLAY]);
        held.desktop.refreshes(hertz, Some(hertz));
        held.sheet_shown();
        held.desktop.run(144);
        let [mut x, y] = held.carry(300);
        let mut nudge = |held: &mut Held| {
            x += 1;
            held.step(PullInput::Move([x, y]), 0);
            held.desktop.core.run_component_tasks();
        };
        let clock = held.desktop.clock.clone();
        let mut slots = [0; 3];
        for _ in 0..3 {
            let next = clock.now() + held.desktop.frame;
            ASKED.set(0);
            for _ in 0..3 {
                clock.advance_to(clock.now() + Duration::from_millis(1));
                nudge(&mut held);
                held.desktop.settle();
            }
            assert_eq!(ASKED.get(), 0, "between two frames at {hertz}");
            // The frame begins with a pose waiting, which steps him before the fade's own wait ends.
            nudge(&mut held);
            clock.advance_to(next);
            held.desktop.changed = [false; 3];
            held.desktop.core.run_frame(next);
            held.desktop.settle();
            held.desktop.core.run_component_tasks();
            held.desktop.settle();
            assert_eq!(ASKED.get(), 1, "in a frame at {hertz}");
            for (slot, changed) in slots.iter_mut().zip(held.desktop.changed) {
                *slot += usize::from(changed);
            }
        }
        let each = if hertz > 60.0 { 1 } else { 3 };
        assert_eq!(slots, [each; 3], "at {hertz}");
        held.desktop.run(144);
        assert_eq!(held.desktop.puffs(), [], "the fade went on at {hertz}");
        ASKED.set(0);
        nudge(&mut held);
        held.desktop.run(3);
        assert_eq!(ASKED.get(), 0, "with nothing out at {hertz}");
    }
}

/// He can be stepped again after a frame's own step, as when a hand at rest moves on. Mutation: let
/// only the first step of a frame change a puff, where there is only one turn too.
#[test]
fn with_no_turns_the_last_step_before_a_frame_is_the_one_that_shows() {
    for told in [Some(60.0), None] {
        let mut held = Held::new(Motion::Full, &[DISPLAY]);
        held.desktop.refreshes(60.0, told);
        held.sheet_shown();
        let [x, y] = held.carry(300);
        let was = held.desktop.puffs();
        let clock = held.desktop.clock.clone();
        clock.advance_to(clock.now() + Duration::from_millis(1));
        held.step(PullInput::Move([x + 1, y]), 0);
        held.desktop.core.run_component_tasks();
        held.desktop.settle();
        let now = held.desktop.puffs();
        // A young one is as strong as it gets for a while.
        let fading = was.iter().filter(|(_, alpha)| *alpha < 0.85);
        assert_eq!(fading.clone().count(), 2, "{was:?}");
        let same = fading.filter(|puff| now.contains(puff)).count();
        assert_eq!(same, 0, "at {told:?}: {was:?} {now:?}");
    }
}

/// Mutations: hold a puff's first picture for its turn; hold its last.
#[test]
fn a_puff_that_takes_turns_shows_and_goes_when_one_that_does_not_would() {
    for hertz in [120.0, 144.0] {
        let shows = |told| carried(hertz, told).into_iter().map(|(_, shows)| shows);
        let mut ended = [0; 3];
        let mut before = [false; 3];
        for (frame, (turned, all)) in shows(Some(hertz)).zip(shows(None)).enumerate() {
            assert_eq!(turned, all, "frame {frame} at {hertz}");
            for i in 0..3 {
                ended[i] += usize::from(before[i] && !turned[i]);
            }
            before = turned;
        }
        assert!(ended.iter().all(|ends| *ends > 1), "{ended:?} at {hertz}");
        assert_eq!(before, [false; 3], "none left behind at {hertz}");
    }
}

/// A picture is taken to be on screen two frames after its words, in the box as that is by then.
/// Mutations: draw the box as soon as it moves; draw it a frame early; hide it two frames longer;
/// never draw one that was reused.
#[test]
fn a_new_puff_s_box_never_shows_the_last_one_s_picture() {
    for (hertz, between) in [60.0, 120.0, 144.0]
        .map(|hertz| [(hertz, false), (hertz, true)])
        .concat()
    {
        let mut held = Held::new(Motion::Full, &[DISPLAY]);
        held.desktop.refreshes(hertz, Some(hertz));
        held.sheet_shown();
        held.desktop.run(if between { 144 } else { 6 });
        let mut before = [[None; 3]; 2];
        let mut reused = 0;
        let mut x = -100.0_f32;
        while x < 1400.0 {
            x += 1500.0 / hertz;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::as_conversions,
                reason = "a place on the display"
            )]
            held.step(PullInput::Move([x as i32, 400]), u32::from(!between));
            if between {
                held.desktop.core.run_component_tasks();
                held.desktop.settle();
                held.desktop.run(1);
            }
            reused += held.boxes_reused(&mut before);
        }
        assert!(reused > 2, "{reused} reused at {hertz}");
    }
}

/// With no puff out no frame is asked for, so a step then says nothing about how old a picture is.
/// Mutation: count such a step as a frame.
#[test]
fn a_rest_hides_the_last_puff_s_picture_no_less() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.desktop.refreshes(144.0, Some(144.0));
    held.sheet_shown();
    held.desktop.run(144);
    let mut before = [[None; 3]; 2];
    let clock = held.desktop.clock.clone();
    // Only the first move after a rest steps him before the next frame does.
    let step = |held: &mut Held, x| {
        clock.advance_to(clock.now() + Duration::from_millis(1));
        held.step(PullInput::Move([x, 400]), 0);
        held.desktop.core.run_component_tasks();
        held.desktop.settle();
    };
    step(&mut held, 800);
    held.desktop.run(6);
    assert_eq!(held.desktop.puffs().len(), 1);
    while !held.desktop.puffs().is_empty() {
        held.desktop.run(1);
        assert_eq!(held.boxes_reused(&mut before), 0);
    }
    step(&mut held, 900);
    held.desktop.run(1);
    assert_eq!(held.boxes_reused(&mut before), 1);
    for _ in 0..6 {
        held.desktop.run(1);
        assert_eq!(held.boxes_reused(&mut before), 0);
    }
    assert_eq!(held.desktop.puffs().len(), 1);
}

/// Mutations: earn puffs on the way home; keep the sheet once he is let go and they are gone.
#[test]
fn a_release_earns_no_more_and_the_sheet_goes_with_the_last_puff() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    let at = held.carry(300);
    let mut left = held.desktop.puffs().len();
    assert!(left > 0);
    held.step(PullInput::Up(at), 1);
    for _ in 0..30 {
        held.desktop.run(1);
        let now = held.desktop.puffs().len();
        assert!(now <= left, "{now} after {left}");
        left = now;
    }
    assert_eq!(left, 0);
    assert_eq!(held.desktop.open("kumo-puffs"), 0);
    held.desktop.run(90);
    assert!(!held.pulls.away(), "a capture may go ahead");
}

/// Mutation: ask for one sheet a pull, so a catch after it closed has no trail.
#[test]
fn a_catch_on_the_way_home_opens_the_sheet_again() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    let at = held.carry(300);
    held.desktop.run(60);
    held.step(PullInput::Up(at), 2);
    assert_eq!(held.desktop.open("kumo-puffs"), 0, "nothing left to show");
    held.tell
        .try_send(|pulls, at| assert!(pulls.grab(8, Origin::Dock, [800, 400], at), "caught"))
        .expect("pumped");
    held.desktop.run(1);
    held.step(PullInput::Move([860, 400]), 2);
    assert_eq!(held.desktop.open("kumo-puffs"), 1);
}

/// Mutations: close the sheet with his window; count one window for the two, so a capture goes
/// ahead with the sheet still up.
#[test]
fn the_sheet_outlives_his_window_while_a_puff_shows_and_no_capture_goes_ahead() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.carry(300);
    held.step(PullInput::Aborted, 5);
    assert_eq!(held.desktop.open("kumo"), 0);
    assert_eq!(held.desktop.open("kumo-puffs"), 1);
    assert_ne!(held.desktop.puffs(), []);
    assert!(held.pulls.away(), "no capture with the sheet up");
    held.desktop.run(30);
    assert_eq!(held.desktop.open("kumo-puffs"), 0);
    assert!(!held.pulls.away());
}

/// Mutation: draw in a sheet the system wouldn't move.
#[test]
fn a_sheet_that_cannot_be_placed_shows_nothing() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    REFUSED.set(true);
    held.sheet_shown();
    held.carry(300);
    assert_eq!(held.desktop.puffs(), []);
}

/// Mutation: keep the first move's answer when the one under his window fails.
#[test]
fn a_sheet_that_cannot_go_under_his_window_shows_nothing() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    let at = held.carry(300);
    assert_ne!(held.desktop.puffs(), []);
    // Taken again before the last puff has faded, he gets a new window.
    held.step(PullInput::Aborted, 5);
    held.tell
        .try_send(|pulls, at| assert!(pulls.grab(8, Origin::Dock, [720, 60], at)))
        .expect("pumped");
    held.desktop.run(1);
    REFUSED.set(true);
    PLACED.take();
    held.desktop.shown("kumo", 400.0);
    held.desktop.run(2);
    assert_eq!(
        PLACED.take().len(),
        1,
        "moved again, to go under his window"
    );
    held.carry(at[0]);
    assert_eq!(held.desktop.puffs(), []);
}

/// Mutation: count an answer for an earlier move as one for the move since refused.
#[test]
fn an_answer_for_an_earlier_move_does_not_stand_for_a_refused_one() {
    let [left, right] = [0, 1440].map(|x| {
        let origin = [x, 0];
        let size = [1440, 900];
        (PhysicalRect { origin, size }, 1.0)
    });
    let mut held = Held::new(Motion::Full, &[left, right]);
    held.desktop.shown("kumo-puffs", 1440.0);
    let at = held.carry(300);
    assert_ne!(held.desktop.puffs(), []);
    REFUSED.set(true);
    held.step(PullInput::Move([1600, 400]), 2);
    held.step(PullInput::Move(at), 2);
    held.carry(at[0]);
    assert_eq!(held.desktop.puffs(), []);
}

/// Mutations: earn puffs with no sheet to show them; and then age them only where one does,
/// which leaves frames owed for good.
#[test]
fn a_sheet_that_cannot_open_asks_for_no_frame_once_he_is_home() {
    for (declared, his) in [(Capabilities::default(), 0), (app_capabilities(), 1)] {
        let mut held = Held::declaring(declared, Motion::Full, &[DISPLAY]);
        assert_eq!(held.desktop.open("kumo"), his);
        if his == 1 {
            // Refused from here on, so only the sheet is.
            held.desktop.core.set_access(Arc::new(Access::default()));
            held.desktop.shown("kumo", 400.0);
            held.desktop.run(4);
        }
        let at = held.carry(300);
        assert_eq!(held.desktop.open("kumo-puffs"), 0, "refused");
        held.desktop.run(2);
        assert!(!held.desktop.core.wants_frame(), "nowhere to draw them");
        held.step(PullInput::Up(at), 90);
        assert!(!held.desktop.core.wants_frame(), "nothing left to step");
    }
}

/// Mutation: leave the sheet up as he sits, above the app he landed on.
#[test]
fn the_sheet_goes_as_he_lands_on_a_window() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.carry(300);
    assert_ne!(held.desktop.puffs(), []);
    let body = Body {
        floor: [700.0, 300.0],
        width: 32.0,
    };
    held.step(PullInput::Landed(Perched { revision: 1, body }), 2);
    assert_eq!(held.desktop.open("kumo-puffs"), 0);
}

/// Off a seat his own window is down at that app's level, and only his first pose in the hand puts
/// it above every window. Mutations: send no pose for the lift; place the sheet as it opens; leave
/// it open while he sits.
#[test]
fn a_lift_off_his_seat_moves_his_window_before_the_sheet_goes_behind_it() {
    const SEAT: Perched = Perched {
        revision: 1,
        body: Body {
            floor: [700.0, 300.0],
            width: 32.0,
        },
    };
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.desktop.shown("kumo", 400.0);
    held.sheet_shown();
    held.carry(300);
    held.step(PullInput::Landed(SEAT), 90);
    assert_eq!(held.desktop.open("kumo-puffs"), 0, "seated");
    PLACED.take();
    HIS.take();

    held.tell
        .try_send(|pulls, at| assert!(pulls.grab(8, Origin::App(SEAT), [700, 290], at)))
        .expect("pumped");
    held.desktop.run(2);
    assert_eq!(held.desktop.open("kumo-puffs"), 1);
    assert!(!HIS.with_borrow(Vec::is_empty), "his window was told");
    assert!(PLACED.with_borrow(Vec::is_empty), "and the sheet was not");
    held.sheet_shown();
    assert_eq!(PLACED.take(), [[-200, -100, 1840, 1100]]);
}

/// Mutation: let the puffs fade on a sheet sized while the dock had another scale.
#[test]
fn the_sheet_goes_when_the_dock_s_scale_changes() {
    let mut held = Held::new(Motion::Full, &[DISPLAY]);
    held.sheet_shown();
    held.carry(300);
    assert_ne!(held.desktop.puffs(), []);
    held.tell
        .try_send(|pulls, at| pulls.placed(Some(peek(Position::TopCenter, 1.5)), at))
        .expect("pumped");
    held.step(PullInput::Lost, 2);
    assert_eq!(held.desktop.open("kumo-puffs"), 0);
}

/// Mutations: open the sheet with reduced motion, or with no display to size it to.
#[test]
fn reduced_motion_or_no_display_opens_no_sheet() {
    for (motion, displays) in [(Motion::Reduced, &[DISPLAY][..]), (Motion::Full, &[][..])] {
        let mut held = Held::new(motion, displays);
        held.carry(300);
        assert_eq!(held.desktop.open("kumo-puffs"), 0, "{motion:?}");
        assert_eq!(
            held.desktop.open("kumo"),
            1,
            "his own window opens as before"
        );
    }
}

/// Mutations: keep the first display's sheet; keep the puffs left in the first one's points.
#[test]
fn a_carry_onto_another_display_moves_the_sheet_there_with_a_fresh_trail() {
    let [left, right] = [
        (
            PhysicalRect {
                origin: [0, 0],
                size: [1440, 900],
            },
            1.0,
        ),
        (
            PhysicalRect {
                origin: [1440, 0],
                size: [2880, 1800],
            },
            2.0,
        ),
    ];
    let mut held = Held::new(Motion::Full, &[left, right]);
    held.desktop.shown("kumo-puffs", 1440.0);
    held.carry(800);
    assert_ne!(held.desktop.puffs(), []);
    PLACED.take();
    held.step(PullInput::Move([1600, 400]), 2);
    assert_eq!(held.desktop.puffs(), [], "nothing of the first display's");
    assert_eq!(held.desktop.open("kumo-puffs"), 1, "one sheet");
    held.desktop.shown("kumo-puffs", 1440.0);
    assert_eq!(PLACED.take(), [[1440, 0, 2880, 1800]]);
    assert!(held.pulls.away());
}

/// Mutation: take the sheet to whatever display he crosses, on the way home too.
#[test]
fn puffs_fade_where_they_were_left_while_he_flies_home_to_another_display() {
    let [left, right] = [0, 1440].map(|x| {
        let origin = [x, 0];
        let size = [1440, 900];
        (PhysicalRect { origin, size }, 1.0)
    });
    let mut held = Held::new(Motion::Full, &[left, right]);
    held.desktop.shown("kumo-puffs", 1440.0);
    // Leftward, so the puffs lie away from his way home.
    for stride in 0..10 {
        held.step(PullInput::Move([2100 - 60 * stride, 400]), 4);
    }
    assert_ne!(held.desktop.puffs(), []);
    held.step(PullInput::Up([1560, 400]), 8);
    assert_ne!(held.desktop.puffs(), [], "still fading");
    held.desktop.run(30);
    assert_eq!(held.desktop.open("kumo-puffs"), 0);
}
