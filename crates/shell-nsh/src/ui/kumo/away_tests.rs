use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kumochi_shell_core::platform::host::WatchGen;
use kumochi_shell_core::platform::host::fixture::sentinel;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::kumo::Facts;
use nsh_core::access::{Access, Capabilities};
use nsh_core::desktop::{DesktopCommand, WindowEvent, WindowState};
use nsh_core::element::{EdgeInsets, Environment, JsEvent, Root};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os as System;
use nsh_core::time::Clock;
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
};

use super::super::tests::{DOCK, FACTS, PULL, Peek, open as peek};
use super::*;
use crate::platform::app::app_capabilities;
use crate::platform::shell::pointer::PullInput;
use crate::platform::shell::pull::{Origin, offer};
use crate::platform::shell::seat::Perched;

thread_local! {
    /// Every frame the window was sent to.
    pub(in crate::ui::kumo) static PLACED: RefCell<Vec<[i32; 4]>> = const { RefCell::new(Vec::new()) };
    /// The last pose it was sent to, the revision of the seat it was for, and whether he rests there.
    static POSED: Cell<Option<(Body, Option<u64>, bool)>> = const { Cell::new(None) };
    /// The watches whose label was told as shown.
    pub(super) static LABELLED: RefCell<Vec<WatchGen>> = const { RefCell::new(Vec::new()) };
    /// Where the next move of a slow carry goes.
    static TO: Cell<[i32; 2]> = const { Cell::new([0; 2]) };
    /// Whether the system refuses to move it.
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

/// The window sent to `pose`, and whether it got there.
pub(super) fn placed(pose: &Pose) -> bool {
    PLACED.with_borrow_mut(|placed| placed.push(pose.sheet.frame(pose.body)));
    POSED.set(Some((pose.body, pose.seat, pose.still)));
    !REFUSED.get()
}

fn access(declared: Capabilities) -> Arc<Access> {
    Arc::new(Access {
        declared,
        ..Access::default()
    })
}

/// Where `place` draws his floor's centre on the desktop, in a window at `frame`.
fn floor(place: Place, frame: [i32; 4], scale: f64) -> [f64; 2] {
    [0, 1].map(|i| f64::from(frame[i]) + f64::from(place.frame[i] + place.k[i]) * scale)
}

/// Mutations: round the window at home; size it for the hand alone, or without his label; keep his
/// width in pixels.
#[test]
fn his_window_holds_him_at_every_scale_and_lands_him_on_the_peek_s_own_pixels() {
    let scales = [1.0_f32, 1.25, 1.5, 2.0];
    for (scale, largest) in scales
        .iter()
        .flat_map(|scale| [(*scale, *scale), (*scale, 3.5)])
    {
        let g = peek(Position::MiddleLeft, scale);
        let home = pull_body(g).expect("open");
        let sheet = Sheet::new(home, scale, largest, 1.0);
        let [left, top, ..] = sheet.cloud.map(f64::from);
        let step = f64::from(scale).ceil();
        assert!(left % step == 0.0 && top % step == 0.0, "on whole points");
        let wide = f64::from(scale);
        let [label, high, gap] = label_room(1.0).map(|part| part * wide);
        let ([x, y], [width, height]) = (sheet.foot, sheet.size.map(f64::from));
        assert!(
            x >= label / 2.0 && x + label / 2.0 <= width && y + gap + high <= height,
            "room for the label"
        );
        let frame = sheet.frame(home);
        assert!(
            frame
                .iter()
                .all(|side| f64::from(*side) % wide.ceil() == 0.0),
            "{scale}: {frame:?}"
        );
        let perch = super::super::tests::place(g, None, 1.0, 0.0).expect("the peek holds him");
        let drawn = sheet.place(home, perch.k[3], wide);
        let at = floor(drawn, frame, wide);
        assert!(
            (at[0] - home.floor[0])
                .abs()
                .max((at[1] - home.floor[1]).abs())
                < 1e-3
        );
        assert!(
            (drawn.k[2] - perch.k[2]).abs() < 1e-4,
            "the peek's own size"
        );
        assert_eq!(drawn.k[3], perch.k[3], "the peek's shadow under him");

        let held = Body {
            floor: [900.3, 411.8],
            width: 48.0 * wide,
        };
        let away = sheet.frame(held);
        assert_eq!(away[2..], frame[2..], "it moves and never resizes");
        let drawn = sheet.place(held, perch.k[3], wide);
        let at = floor(drawn, away, wide);
        assert!(
            (at[0] - held.floor[0])
                .abs()
                .max((at[1] - held.floor[1]).abs())
                <= 0.501
        );
        assert!((drawn.k[2] * BODY - 48.0).abs() < 1e-3);
        for (body, width) in [(home, home.width), (held, held.width)] {
            let unit = width / f64::from(BODY);
            let [left, top, wide, high] = sheet.frame(body).map(f64::from);
            let [across, rise, drop] = BOX.map(|part| f64::from(part) * unit);
            assert!(
                left <= body.floor[0] - across + 0.5 && left + wide >= body.floor[0] + across - 0.5
            );
            assert!(top <= body.floor[1] - rise + 0.5 && top + high >= body.floor[1] + drop - 0.5);
        }
    }
}

/// The desktop as the renderer has it: which layer draws whom, and where.
struct Desktop {
    core: Core<ApproxTextEngine>,
    clock: Clock,
    window: Option<NodeId>,
    /// The size it was opened at.
    opened: Option<Size<Points>>,
    /// Each layer's floor centre across its box and his unit, the peek's first.
    layers: Vec<(NodeId, [f32; 2])>,
    /// Every text on screen, and its height in points.
    texts: Vec<(NodeId, String, f32)>,
    /// The shader source each layer was last sent.
    sources: HashMap<NodeId, u64>,
    /// Which layer each new picture was for, and how tall it has his left eye.
    sent: Vec<(NodeId, f32)>,
    /// How much of a trail the peek's picture was last sent.
    trail: f32,
    /// Whether the renderer has drawn a frame of his window's layer.
    draws: bool,
}

impl Desktop {
    /// The peek mounted with whatever `PULL` and `DOCK` hold.
    fn mounted(clock: Clock) -> Self {
        Self::mounted_at(clock, 1.0)
    }

    /// With the person's text `text` times as large.
    fn mounted_at(clock: Clock, text: f32) -> Self {
        Self::mounted_as(clock, access(app_capabilities()), text)
    }

    fn mounted_with(clock: Clock, access: Arc<Access>) -> Self {
        Self::mounted_as(clock, access, 1.0)
    }

    fn mounted_as(clock: Clock, access: Arc<Access>, text: f32) -> Self {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_environment(Environment {
            os: System::MacOs,
            font_scale: text,
            ..Environment::default()
        });
        core.set_font_scale(text);
        core.set_access(access);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Peek>(|| ()));
        Self {
            core,
            clock,
            window: None,
            opened: None,
            layers: Vec::new(),
            texts: Vec::new(),
            sources: HashMap::new(),
            sent: Vec::new(),
            trail: 0.0,
            draws: false,
        }
    }

    /// Runs `frames` frames.
    fn run(&mut self, frames: u32) {
        for _ in 0..frames {
            let at = self.clock.now() + Duration::from_nanos(16_666_667);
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
                let mut events = Vec::new();
                self.core.take_events(&mut events);
                for event in events {
                    if let JsEvent::Event(id, kind @ EventKind::Layout, payload) = event {
                        self.core.component_event(id, kind, &payload);
                    }
                }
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
                MountItem::Shader {
                    id,
                    layer: Some(layer),
                } => {
                    let seen = [32, 34].map(|word| f32::from_bits(layer.uniforms[word]));
                    if let Some((_, words)) = self.layers.iter_mut().find(|(node, _)| *node == id) {
                        *words = seen;
                    } else {
                        self.layers.push((id, seen));
                    }
                    self.sources.insert(id, layer.source_revision);
                    self.sent.push((id, f32::from_bits(layer.uniforms[7])));
                    if self.layers[0].0 == id {
                        self.trail = f32::from_bits(layer.uniforms[43]);
                    }
                    if (self.draws || self.layers[0].0 == id)
                        && let Some(payload) =
                            self.core.shader_first_frame(id, layer.source_revision)
                    {
                        self.core.component_event(id, EventKind::Ready, &payload);
                    }
                }
                MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } if matches!(*command, DesktopCommand::OpenWindow(ref open) if open.options.id == "kumo") =>
                {
                    let DesktopCommand::OpenWindow(open) = *command else {
                        unreachable!("matched above");
                    };
                    let got = &open.options.attributes;
                    assert_eq!((got.focusable, got.activate), (Some(false), Some(false)));
                    assert_eq!(got.transparent, Some(true));
                    self.window = Some(id);
                    self.opened = open.options.default_size;
                }
                MountItem::Text {
                    id, text, content, ..
                } => {
                    self.texts.retain(|(node, ..)| *node != id);
                    self.texts
                        .push((id, text.text.clone(), content.size.height.0));
                }
                MountItem::Delete { id } => {
                    self.texts.retain(|(node, ..)| *node != id);
                    self.layers.retain(|(node, _)| *node != id);
                    self.window.take_if(|window| *window == id);
                }
                _ => {}
            }
        }
    }

    /// The system reports his window on screen, `width` points wide.
    fn shown(&mut self, width: f32) {
        self.reported(width, [true, false]);
    }

    /// The system has his window `width` points wide, which its state doesn't say yet.
    fn sized(&mut self, width: f32) {
        let window = self.window.expect("his window");
        let size = Size::new(Points(width), Points(100.0));
        self.core.set_root_size(window, size, EdgeInsets::default());
    }

    fn reported(&mut self, width: f32, [visible, minimized]: [bool; 2]) {
        self.sized(width);
        let mut state = WindowState::default();
        (state.visible, state.minimized) = (visible, minimized);
        state.content_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(100.0)));
        self.core.component_event(
            self.window.expect("his window"),
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
        );
        self.settle();
    }

    /// The renderer says his window's layer has drawn its first frame.
    fn ready(&mut self) {
        let (id, _) = self.layers[1];
        let source = self.sources[&id];
        if let Some(payload) = self.core.shader_first_frame(id, source) {
            self.core.component_event(id, EventKind::Ready, &payload);
        }
        self.settle();
    }

    /// Whether each layer draws him: the peek's, then his window's.
    fn draws_him(&self) -> Vec<bool> {
        self.layers.iter().map(|(_, [x, _])| *x > 0.0).collect()
    }
}

/// Mutations: leave him on the peek too; vacate the peek before his window shows him; close the
/// window as he lands; keep it open after; tell the pump nothing of it.
#[test]
fn he_is_drawn_once_from_the_grab_to_the_landing() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    pulls.step(PullInput::Move([830, 360]), clock.now());
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls.clone(), inputs)));
    PLACED.take();

    let mut desktop = Desktop::mounted(clock);
    desktop.run(3);
    let home = pull_body(g).expect("open");
    let sheet = Sheet::new(home, 1.0, 1.0, 1.0);
    assert_eq!(
        desktop.draws_him(),
        [true, false],
        "his window isn't up yet"
    );
    assert!(PLACED.take().is_empty(), "nor known to the system");
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(sheet.size[0] as f32);
    assert_eq!(
        desktop.draws_him(),
        [true, false],
        "its shader hasn't drawn"
    );
    desktop.draws = true;
    desktop.run(1);
    assert_eq!(desktop.draws_him(), [false, true], "handed over at once");

    desktop.run(90);
    let [x, y, width, height] = *PLACED.take().last().expect("moved");
    assert_eq!([width, height], sheet.size);
    let grip = [830.0, 360.0];
    let at = [f64::from(x) + sheet.foot[0], f64::from(y) + sheet.foot[1]];
    assert!(
        (at[0] - grip[0]).hypot(at[1] - grip[1]) < 48.0,
        "under the hand: {at:?}"
    );
    assert!(
        (desktop.layers[1].1[1] * BODY - 48.0).abs() < 0.3,
        "carried at 48"
    );

    let window = desktop.window;
    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    assert!(
        (0..90).any(|_| {
            desktop.run(1);
            desktop.draws_him()[0]
        }),
        "he comes home"
    );
    assert!(pulls.away(), "his window is still open");
    tell.try_send(|pulls, at| {
        assert!(pulls.grab(8, Origin::Dock, [800, 60], at));
        pulls.step(PullInput::Move([830, 360]), at);
    })
    .expect("pumped");
    for _ in 0..30 {
        desktop.run(1);
        assert_eq!(desktop.window, window, "caught as he landed, he keeps it");
        assert_ne!(desktop.draws_him()[0], desktop.draws_him()[1], "drawn once");
    }

    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    let mut landed = false;
    for _ in 0..90 {
        desktop.run(1);
        let draws = desktop.draws_him();
        landed |= draws[0];
        let shows = draws.iter().filter(|shown| **shown).count();
        assert_eq!(shows, 1, "never gone and never two of him");
        assert!(desktop.window.is_some() || landed, "the peek has him first");
    }
    assert_eq!(PLACED.take().last(), Some(&sheet.frame(home)));
    assert_eq!(desktop.draws_him(), [true], "home, and his window gone");
    assert!(desktop.window.is_none());
    assert!(!pulls.away(), "a capture may go ahead");
}

/// The dock is drawn again for each picture the peek's layer is sent and each step its box takes.
/// Mutations: let the empty box follow him; send it each pose he takes; drop the trail with him;
/// keep the box empty when he is home.
#[test]
fn the_peek_s_empty_picture_is_left_alone_while_he_is_away() {
    FACTS.set(Facts::READY);
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.run(5);
    let sheet = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(sheet.size[0] as f32);
    let peeks = desktop.layers[0].0;
    let stands = |desktop: &Desktop| {
        let at = desktop.core.measure(peeks).expect("laid out").page;
        [at.x.0, at.y.0].map(f32::round)
    };
    desktop.draws = true;
    desktop.run(1);
    assert_eq!(desktop.draws_him(), [false, true]);
    assert!(desktop.trail > 0.0, "the trail fades as he goes");
    let steps: [fn(&KumoPull, Instant); 3] = [
        |pulls, at| pulls.step(PullInput::Move([830, 360]), at),
        |pulls, at| pulls.step(PullInput::Move([700, 420]), at),
        |pulls, at| pulls.step(PullInput::Move([900, 300]), at),
    ];
    tell.try_send(steps[0]).expect("pumped");
    desktop.run(30);
    assert_eq!(desktop.trail.to_bits(), 0);
    let home = stands(&desktop);
    desktop.sent.clear();
    for step in steps.into_iter().cycle().skip(1).take(30) {
        tell.try_send(step).expect("pumped");
        desktop.run(10);
        assert_eq!(stands(&desktop), home, "it stays where the peek has it");
    }
    let his = desktop.layers[1].0;
    let eyes = |of| {
        let sent = desktop.sent.iter().filter(move |(id, _)| *id == of);
        sent.map(|(_, eye)| *eye).collect::<Vec<_>>()
    };
    let (open, shut) = eyes(his)
        .into_iter()
        .fold((0.0_f32, f32::MAX), |(open, shut), eye| {
            (open.max(eye), shut.min(eye))
        });
    assert!(shut < open / 2.0, "he blinks meanwhile: {shut} of {open}");
    assert_eq!(
        eyes(peeks),
        [0.0; 0],
        "a picture of nothing isn't sent again"
    );

    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    desktop.run(120);
    assert_eq!(desktop.draws_him(), [true], "home");
    assert_eq!(stands(&desktop), home);
}

/// A picture is taken to be on screen two frames after its words, in the box as that is by then.
/// Mutations: send the box home with the words that empty it, or a frame later; leave it where it was;
/// empty the picture as it was last lifted and again as it is at home; empty it in the pose he has.
#[test]
fn the_peek_s_box_goes_home_only_once_its_last_trail_is_off_the_screen() {
    FACTS.set(Facts::READY);
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a place on the peek"
    )]
    let [x, y] = pull_body(g)
        .expect("open")
        .floor
        .map(|side| side as i32 - 4);
    assert!(pulls.grab(7, Origin::Dock, [x, y], clock.now()));
    let (tell, inputs) = async_channel::unbounded::<fn(&KumoPull, Instant)>();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.run(5);
    let peeks = desktop.layers[0].0;
    let stands = |desktop: &Desktop| {
        let at = desktop.core.measure(peeks).expect("laid out").page;
        [at.x.0, at.y.0]
    };
    desktop.shown(400.0);
    desktop.draws = true;
    desktop.run(1);
    assert_eq!(desktop.draws_him(), [false, true]);
    // Long enough that he blinks as the box goes home.
    desktop.run(192);
    let mut before = [(stands(&desktop), desktop.trail); 2];
    let mut last = before[0].0;
    for down in 0..60 {
        if desktop.trail > 0.0 {
            desktop.sent.clear();
        }
        TO.set([x, y + 2 * down]);
        tell.try_send(|pulls, at| pulls.step(PullInput::Move(TO.get()), at))
            .expect("pumped");
        desktop.run(1);
        let now = stands(&desktop);
        let (was, trail) = before[0];
        let moved = (now[0] - was[0]).hypot(now[1] - was[1]);
        if trail > 0.0 {
            assert!(moved < 16.0, "{trail} of the trail moved {moved}");
            last = now;
        }
        before = [before[1], (now, desktop.trail)];
    }
    assert_eq!(desktop.trail.to_bits(), 0);
    let home = stands(&desktop);
    let went = (last[0] - home[0]).hypot(last[1] - home[1]);
    assert!(went > 16.0, "{went} from its last trail");
    let empty = desktop.sent.iter().filter(|(id, _)| *id == peeks).count();
    assert_eq!(
        empty, 1,
        "one empty picture, however far its box still goes"
    );
}

/// He swings past his place on the way home. Mutations: show the trail by how near he is; hide it
/// for good.
#[test]
fn the_peek_s_trail_shows_again_only_once_he_has_landed() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.run(5);
    let home = pull_body(g).expect("open");
    let sheet = Sheet::new(home, 1.0, 1.0, 1.0);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(sheet.size[0] as f32);
    desktop.draws = true;
    tell.try_send(|pulls: &KumoPull, at| pulls.step(PullInput::Move([800, 660]), at))
        .expect("pumped");
    desktop.run(60);
    assert_eq!(desktop.trail.to_bits(), 0);
    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    let rests = sheet.frame(home);
    let mut flight = Vec::new();
    for _ in 0..70 {
        desktop.run(1);
        let [x, y, ..] = PLACED.with_borrow(|to| *to.last().expect("moved"));
        flight.push((
            (x - rests[0]).abs().max((y - rests[1]).abs()),
            desktop.trail,
        ));
    }
    let far = flight
        .iter()
        .rposition(|(off, _)| *off > 2)
        .expect("he flies");
    assert!(
        flight[..=far].iter().all(|(_, trail)| trail.to_bits() == 0),
        "{flight:?}"
    );
    assert!(
        flight[far..].is_sorted_by(|(_, was), (_, is)| was <= is),
        "{flight:?}"
    );
    assert!(flight.last().expect("70").1 > 0.9, "{flight:?}");
}

/// Mutation: hand over once his window has drawn, though the system can't move it yet.
#[test]
fn a_window_that_draws_before_the_system_has_it_leaves_him_on_the_peek() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (_tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    PLACED.take();

    let mut desktop = Desktop::mounted(clock);
    desktop.draws = true;
    desktop.run(5);
    assert_eq!(desktop.draws_him(), [true, false]);
    assert!(PLACED.take().is_empty(), "nowhere to put him yet");
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32);
    desktop.run(1);
    assert_eq!(desktop.draws_him(), [false, true]);
}

/// Mutations: end his window with the peek he left; draw him nowhere on a closed dock; tell a label
/// as shown before it could be, or for a pull with none.
#[test]
fn he_outlives_the_peek_he_was_pulled_from_until_he_is_home() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls.clone(), inputs)));
    let (confirm, docks) = async_channel::unbounded();
    DOCK.replace(Some(docks));
    LABELLED.take();
    let mut desktop = Desktop::mounted(clock);
    desktop.run(3);
    tell.try_send(|pulls, _| pulls.offered(7, Some(offer())))
        .expect("pumped");
    desktop.run(10);
    assert!(LABELLED.take().is_empty(), "his window isn't up yet");
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    let width = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32;
    desktop.shown(width);
    desktop.draws = true;
    desktop.run(10);
    assert_eq!(LABELLED.take(), [offer().watch], "once it could be read");

    tell.try_send(|pulls, at| {
        let body = Body {
            floor: [500.0, 300.0],
            width: 32.0,
        };
        pulls.step(PullInput::Landed(Perched { revision: 1, body }), at);
    })
    .expect("pumped");
    let shut = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..g
    };
    pulls.placed(Some(shut), desktop.clock.now());
    confirm.try_send(shut).expect("heard");
    let window = desktop.window;
    desktop.run(120);
    assert_eq!(
        desktop.window, window,
        "the same window, the peek long gone"
    );
    desktop.reported(width, [false; 2]);
    desktop.run(5);
    let him = desktop.layers.last().expect("drawn").1;
    assert!(
        him[0] > 0.0 && (him[1] * BODY - 32.0).abs() < 0.3,
        "his own still, hidden with the window he sits on: {him:?}"
    );
    assert_eq!(LABELLED.take(), [], "no label to show");

    tell.try_send(|pulls, at| pulls.perched(None, at))
        .expect("pumped");
    desktop.run(120);
    assert!(
        desktop.window.is_none() && !pulls.away(),
        "home, in the bar"
    );
}

/// The spring's last frames are in the whole pixels he sits in, a little off his seat. Mutation: send
/// no pose for a change within the same pixels, so nobody hears that he sits still.
#[test]
fn the_last_pose_as_he_lands_is_his_seat_itself() {
    /// Ten pixels off the hand each way, on whole ones.
    fn seat() -> Body {
        let (held, ..) = POSED.get().expect("moved");
        Body {
            floor: held.floor.map(|side| side.round() + 10.0),
            width: 32.0,
        }
    }
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    pulls.step(PullInput::Move([830, 360]), clock.now());
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.draws = true;
    desktop.run(3);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32);
    desktop.run(90);
    let there = seat();
    tell.try_send(|pulls, at| {
        let body = seat();
        pulls.step(PullInput::Landed(Perched { revision: 4, body }), at);
    })
    .expect("pumped");
    desktop.run(90);
    assert_eq!(POSED.take(), Some((there, Some(4), true)));
}

/// Mutations: name the window before his own shows; leave the name up over nothing; keep its size in
/// points where his window keeps pixels, or in the dock's pixels over a window of another scale;
/// wait for his window to say what scale it is on.
#[test]
fn the_label_shows_with_him_while_a_window_would_take_him() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    let named = |desktop: &Desktop| {
        let name = "Drop on SENTINEL-TITLE-7f3a";
        let label = desktop.texts.iter().find(|(_, text, _)| text == name);
        label.map(|(.., height)| *height)
    };
    tell.try_send(|pulls, _| pulls.offered(7, Some(offer())))
        .expect("pumped");
    desktop.run(5);
    assert_eq!(named(&desktop), None, "his window isn't up yet");
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    let width = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32;
    desktop.shown(width);
    desktop.draws = true;
    desktop.run(5);
    let height = named(&desktop).expect("named");
    // Half his window's points: it is on a display of twice the scale, and he is still moving.
    desktop.run(90);
    let points = |desktop: &Desktop| desktop.layers[1].1[1] * BODY;
    assert!((points(&desktop) - 48.0).abs() < 0.3);
    desktop.sized(width / 2.0);
    desktop.run(2);
    let there = named(&desktop).expect("still named");
    assert!(
        (there * 2.0 - height).abs() < 0.1,
        "as many pixels on a display of twice the scale: {height}, {there}"
    );
    let him = points(&desktop);
    assert!((him - 24.0).abs() < 0.2, "and so is he: {him}");
    tell.try_send(|pulls, _| {
        let mut there = offer();
        there.dpi = 192;
        pulls.offered(7, Some(there));
    })
    .expect("pumped");
    desktop.run(2);
    let there = named(&desktop).expect("named still");
    assert!(
        (there - height).abs() < 0.1,
        "as large as text there: {height}, {there}"
    );
    tell.try_send(|pulls, _| pulls.offered(7, None))
        .expect("pumped");
    desktop.run(5);
    assert_eq!(named(&desktop), None, "over nothing");
}

/// Mutations: centre it in its room, whichever side of a display cuts that; keep it under him where it
/// doesn't fit; leave it short of the edge there; cut a name that fits; take the first side for the
/// left whichever way the person reads.
#[test]
fn the_label_is_centred_under_him_unless_the_display_ends_too_soon() {
    thread_local! {
        /// Where the work area ends, left and right of him.
        static ENDS: Cell<[i32; 2]> = const { Cell::new([0; 2]) };
    }
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.run(5);
    let sheet = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(sheet.size[0] as f32);
    desktop.draws = true;
    desktop.run(90);
    // The name takes 208 points here, and its ground 13 more on each side.
    let half = 117.0;
    for rtl in [false, true] {
        desktop.core.set_environment(Environment {
            os: System::MacOs,
            rtl,
            ..Environment::default()
        });
        for (left, right, across) in [
            (900, 900, [-half, half]),
            (900, 140, [-half, half]),
            (140, 900, [-half, half]),
            (900, 80, [80.0 - 2.0 * half, 80.0]),
            (80, 900, [-80.0, 2.0 * half - 80.0]),
            (900, 40, [40.0 - 2.0 * half, 40.0]),
            (40, 900, [-40.0, 2.0 * half - 40.0]),
            (80, 100, [-80.0, 100.0]),
        ] {
            ENDS.set([left, right]);
            tell.try_send(|pulls, _| {
                let ([left, right], (body, ..)) = (ENDS.get(), POSED.get().expect("moved"));
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::as_conversions,
                    reason = "a place on the desktop"
                )]
                let foot = body.floor[0].round() as i32;
                let mut there = offer();
                (there.area.left, there.area.right) = (foot - left, foot + right);
                pulls.offered(7, Some(there));
            })
            .expect("pumped");
            desktop.run(3);
            let named = |(_, text, _): &&(NodeId, String, f32)| text.starts_with("Drop on");
            let (node, ..) = desktop.texts.iter().find(named).expect("named");
            let name = desktop.core.measure(*node).expect("laid out");
            let start = f64::from(name.page.x.0) - 13.0 - sheet.foot[0];
            let end = start + f64::from(name.frame.size.width.0) + 26.0;
            assert!(
                (start - across[0]).abs() < 1.1 && (end - across[1]).abs() < 1.1,
                "{left} and {right}, rtl {rtl}: {start} to {end}, not {across:?}"
            );
        }
    }
}

/// Mutations: hang the label by the points his own window is in; leave no room for him or his label at
/// the size of the largest display.
#[test]
fn his_label_stays_inside_the_one_window_across_displays_of_other_scales() {
    for opened in [1.0_f32, 1.5, 2.0] {
        let g = peek(Position::TopCenter, opened);
        let sheet = Sheet::new(pull_body(g).expect("open"), opened, opened, 1.0);
        let [wide, high] = sheet.size.map(f64::from);
        let body = Body {
            floor: [900.0, 400.0],
            width: 48.0 * f64::from(opened),
        };
        let area = PhysicalRect {
            right: 1920,
            bottom: 1040,
            ..PhysicalRect::default()
        };
        for largest in [1.0_f32, 2.0, 3.5] {
            let there = f64::from(largest.max(opened));
            let sheet = Sheet::new(pull_body(g).expect("open"), opened, largest, 1.0);
            let [x, y] = sheet.foot;
            let [wide, high] = sheet.size.map(f64::from);
            let unit = 48.0 * there / f64::from(BODY);
            let [across, rise, drop] = BOX.map(|part| f64::from(part) * unit);
            assert!(x >= across && x + across <= wide, "{opened} to {largest}");
            assert!(y >= rise && y + drop <= high, "{opened} to {largest}");
            let [left, top, width, height] = sheet.cloud.map(f64::from);
            assert!(left <= x - across && left + width >= x + across);
            assert!(top <= y - rise && top + height >= y + drop);
            let body = Body {
                width: 48.0 * there,
                ..body
            };
            let [left, top, width, height, _] =
                hung(sheet, body, area, [there, 1.0]).map(f64::from);
            assert!(
                (width - 320.0 * there).abs() < 0.01,
                "{opened} to {largest}"
            );
            assert!(left > -0.01 && left + width < wide + 0.01 && top + height <= high);
        }
        for here in [1.0_f32, 1.5, 2.0] {
            let [left, top, width, height, _] =
                hung(sheet, body, area, [opened, here].map(f64::from))
                    .map(|part| f64::from(part * here));
            let near = |a: f64, b: f64| (a - b).abs() < 0.01;
            assert!(near(width, 320.0 * f64::from(opened)), "{opened} on {here}");
            assert!(
                left > -0.01 && left + width < wide + 0.01,
                "{opened} on {here}"
            );
            assert!(near(top, sheet.foot[1] + 10.0 * f64::from(opened)));
            assert!(top + height <= high, "{opened} on {here}");
        }
    }
}

/// Mutations: hang it under him whatever is there; let a side of the screen cut it; leave room over
/// him for his picture alone, or for his width at rest; keep its room when text is larger.
#[test]
fn the_label_is_on_screen_wherever_a_title_bar_can_take_him() {
    // The dock's display, the largest and the one he is over; at rest and at the spring's widest.
    let displays = [
        [1.0_f32, 1.0, 1.0],
        [1.5, 1.5, 1.5],
        [2.0, 2.0, 2.0],
        [1.0, 2.0, 2.0],
        [1.0, 3.5, 1.0],
        [1.5, 3.5, 3.5],
        [2.0, 2.0, 1.0],
    ];
    for ([opened, largest, there], swing, text) in displays.into_iter().flat_map(|display| {
        [
            (display, 1.0, 1.0),
            (display, 1.163, 1.0),
            (display, 1.0, 2.25),
        ]
    }) {
        let wide = f64::from(there);
        let sheet = Sheet::new(
            pull_body(peek(Position::TopCenter, opened)).expect("open"),
            opened,
            largest,
            text,
        );
        let width = 48.0 * wide * swing;
        // A second display, down and right of the main one, with no taskbar.
        let area = PhysicalRect {
            left: 1920,
            top: 200,
            right: 3840,
            bottom: 1280,
        };
        let [low, high] =
            [[area.left, area.top], [area.right, area.bottom]].map(|corner| corner.map(f64::from));
        for pointer in [
            [1921.0, 215.0],
            [2800.0, 1265.0],
            [3839.0, 1279.0],
            [2800.0, 700.0],
        ] {
            for grip in [[-0.5, 0.25], [0.5, 0.0], [0.0, 0.68]] {
                let floor = [0, 1].map(|i| pointer[i] + grip[i] * width);
                let body = Body { floor, width };
                let [x, y, ..] = sheet.frame(body).map(f64::from);
                let [left, top, across, down, _] =
                    hung(sheet, body, area, [wide, 1.0]).map(f64::from);
                let near = |a: f64, b: f64| (a - b).abs() < 0.51;
                let at = format!("{opened} {largest} {there} {swing} {text} {pointer:?} {grip:?}");
                let tall = if text > 1.0 { 57.0 } else { 32.0 };
                assert!(near(down, tall * wide), "{at}");
                assert!(across >= 130.0 * wide, "room to read it: {at}");
                // Nothing cuts it in the middle of a display this wide for it.
                if (2799.0..2801.0).contains(&pointer[0]) && there < 2.0 {
                    let whole = 320.0 * f64::from(text) * wide;
                    assert!(near(across, whole), "{across} of {whole}: {at}");
                }
                assert!(x + left > low[0] - 0.51 && y + top > low[1] - 0.51, "{at}");
                assert!(
                    x + left + across < high[0] + 0.51 && y + top + down < high[1] + 0.51,
                    "{at}"
                );
                let head = floor[1] - 0.68 * width;
                assert!(
                    y + top > floor[1] || (head - y - top - down - 10.0 * wide).abs() < 0.51,
                    "clear of him: {at}"
                );
                let [w, h] = sheet.size.map(f64::from);
                assert!(
                    left > -0.01 && top > -0.01 && left + across < w && top + down <= h,
                    "inside his window: {at}"
                );
            }
        }
    }
}

/// Mutation: size his window for text as large as the design's, whatever the person chose.
#[test]
fn his_window_has_room_for_the_label_at_the_persons_text_size() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    for text in [1.0, 2.25] {
        let pulls = KumoPull::enabled();
        let g = peek(Position::TopCenter, 1.0);
        pulls.placed(Some(g), clock.now());
        assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
        let (_tell, inputs) = async_channel::unbounded();
        PULL.replace(Some((pulls, inputs)));
        let mut desktop = Desktop::mounted_at(clock.clone(), text);
        desktop.run(5);
        let room = desktop.opened;
        let [wide, high] = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, text).size;
        #[expect(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a small window"
        )]
        let sheet = size(px(wide as f32), px(high as f32));
        assert_eq!(room, Some(sheet), "{text}");
    }
}

/// Mutation: name an app that gave no name.
#[test]
fn the_label_names_the_app_or_says_so_without_one() {
    with_catalog(|words| {
        assert_eq!(drop_on(words, &sentinel()), "Drop on SENTINEL-TITLE-7f3a");
        assert_eq!(drop_on(words, &Label::new(&[])), "Drop on this app");
    });
}

/// Mutation: let his window go on showing him where he was, or start to, once the peek has him back.
#[test]
fn a_return_with_no_way_back_leaves_no_second_kumo_where_he_was() {
    for ready in [true, false] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let pulls = KumoPull::enabled();
        let g = peek(Position::TopCenter, 1.0);
        pulls.placed(Some(g), clock.now());
        assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
        pulls.step(PullInput::Move([830, 360]), clock.now());
        let (tell, inputs) = async_channel::unbounded();
        PULL.replace(Some((pulls, inputs)));
        let mut desktop = Desktop::mounted(clock);
        desktop.run(3);
        #[expect(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a small window"
        )]
        desktop.shown(Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32);
        desktop.draws = ready;
        desktop.run(1);
        assert_eq!(desktop.draws_him(), [!ready, ready]);

        tell.try_send(|pulls, at| pulls.step(PullInput::Aborted, at))
            .expect("pumped");
        desktop.run(1);
        assert_eq!(desktop.draws_him(), [true, false], "at once");
        assert!(desktop.window.is_some());
        desktop.ready();
        assert_eq!(desktop.draws_him(), [true, false], "a late first frame");
        desktop.run(3);
        assert_eq!(desktop.draws_him(), [true]);
    }
}

/// Mutations: hand over to a window the system hasn't shown yet; keep him in one that is minimized.
#[test]
fn a_window_that_is_not_on_screen_leaves_him_on_the_peek() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (_tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    PLACED.take();
    let mut desktop = Desktop::mounted(clock);
    desktop.draws = true;
    desktop.run(3);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    let width = Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32;
    for (visible, minimized, draws) in [
        (false, false, [true, false]),
        (true, false, [false, true]),
        (true, true, [true, false]),
        (true, false, [false, true]),
    ] {
        desktop.reported(width, [visible, minimized]);
        desktop.run(1);
        assert!(!PLACED.with_borrow(Vec::is_empty), "moved while hidden");
        assert_eq!(desktop.draws_him(), draws, "{visible} {minimized}");
    }
}

/// Mutation: hand over once the first move is sent, wherever the window is.
#[test]
fn a_window_whose_first_move_is_refused_leaves_him_on_the_peek_until_one_works() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted(clock);
    desktop.draws = true;
    desktop.run(60);
    PLACED.take();
    REFUSED.set(true);
    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "a small window"
    )]
    desktop.shown(Sheet::new(pull_body(g).expect("open"), 1.0, 1.0, 1.0).size[0] as f32);
    desktop.run(5);
    assert_eq!(PLACED.take().len(), 1, "one move under a still grip");
    assert_eq!(desktop.draws_him(), [true, false]);

    REFUSED.set(false);
    let pull: fn(&KumoPull, Instant) = |pulls, at| pulls.step(PullInput::Move([830, 360]), at);
    tell.try_send(pull).expect("pumped");
    desktop.run(2);
    assert_eq!(desktop.draws_him(), [false, true]);
}

/// Mutation: ask for a window again on every move of a pull that was refused one.
#[test]
fn a_refused_window_is_asked_for_once_a_pull() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    let g = peek(Position::TopCenter, 1.0);
    pulls.placed(Some(g), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));
    let mut desktop = Desktop::mounted_with(clock, access(Capabilities::default()));
    desktop.run(5);
    assert!(desktop.window.is_none(), "refused");
    desktop.core.set_access(access(app_capabilities()));
    let pull: fn(&KumoPull, Instant) = |pulls, at| pulls.step(PullInput::Move([830, 360]), at);
    tell.try_send(pull).expect("pumped");
    desktop.run(20);
    assert!(desktop.window.is_none(), "not again in this one");
    assert_eq!(desktop.draws_him(), [true], "the peek draws him");
    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    desktop.run(90);
    tell.try_send(|pulls, at| assert!(pulls.grab(8, Origin::Dock, [800, 60], at)))
        .expect("pumped");
    desktop.run(5);
    assert!(desktop.window.is_some(), "the next one asks");
}
