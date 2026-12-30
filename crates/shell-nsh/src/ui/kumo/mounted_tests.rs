//! Kumo's view mounted on `NativeShell`'s core with no window and no GPU: what it asks of the frame
//! clock, what it sends the renderer, and what a step of the core allocates.

use std::cell::{Cell, RefCell};
use std::sync::Weak;
use std::time::{Duration, SystemTime};

use kumochi_protocol::message::{AppearanceSettings, KumoRate, KumoStyle};
use kumochi_shell_core::escape::Escape;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{Action, Visibility};
use kumochi_shell_core::presence::kumo::{Facts, Mood, Run};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::desktop::{Display, DisplayId};
use nsh_core::element::{
    Component, IntoElement, NoEvent, ParentElement, Root, Scope, SignalEquals, computed, effect,
    signal, signal_with, spawn, timer, view,
};
use nsh_core::time::{Clock, ClockGuard, FRAME, Instant};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Command, Core, EventKind, GlassEffect, LiveRegion,
    MountItem, Points, Size,
};

use super::Preset;
use super::view::{HeaderKumo, displayed_facts, header_face, listening_face, on_peek};
use crate::platform::shell::pull::KumoPull;
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::platform::{counting, fine_held};
use crate::ui::motion::Reveal;
use crate::ui::theme::Backdrop;
use crate::ui::{card, theme};
use crate::words::catalog;

thread_local! {
    static OFFER: RefCell<Weak<Action>> = const { RefCell::new(Weak::new()) };
    static PEEK_COPY: Cell<Option<PeekCopy>> = const { Cell::new(None) };
    static PLACEMENTS: Cell<Vec<(u64, Option<DockGeometry>)>> = const { Cell::new(Vec::new()) };
    static GROUNDS: Cell<Vec<(u64, Choice)>> = const { Cell::new(Vec::new()) };
    static RATES: Cell<Vec<(u64, KumoRate)>> = const { Cell::new(Vec::new()) };
    static STYLES: Cell<Vec<(u64, KumoStyle)>> = const { Cell::new(Vec::new()) };
    /// The levels the root holds for the hold, each from so many ms on; one at 0 is set before the
    /// peek mounts.
    static HEARD: Cell<Vec<(u64, VoiceLevel)>> = const { Cell::new(Vec::new()) };
    /// When the shortcut's chord goes down, each so many ms after the mount.
    static CHORDS: Cell<Vec<u64>> = const { Cell::new(Vec::new()) };
    /// How many chords went down before the mount.
    static CHORDS_BEFORE: Cell<u64> = const { Cell::new(0) };
    static PRESET: Cell<Option<Preset>> = const { Cell::new(None) };
    static BAR_FACTS: Cell<Told> = const { Cell::new(Told::UNLINKED) };
    static REFRESH_HZ: Cell<Option<f32>> = const { Cell::new(None) };
    /// Whether the renderer reports each new layer's first shaded frame as it commits.
    static DRAWS: Cell<bool> = const { Cell::new(true) };
    static WATCH_PANEL: Cell<bool> = const { Cell::new(false) };
    static WATCH_EYES: Cell<bool> = const { Cell::new(false) };
    static PANEL_OPACITY: Cell<f32> = const { Cell::new(0.0) };
}

/// A later change to what the ground is asked for.
#[derive(Clone, Copy)]
enum Choice {
    Saved(AppearanceSettings),
    Drawable(Backdrop),
}

/// The held-open peek's ground alone, Blurred on a system that can blur until `GROUNDS` says
/// otherwise.
struct Ground;

impl Component for Ground {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let geometry = signal(Some(open()));
        let reveal = Reveal::new(geometry, Preset::parse("ready:still"));
        let appearance = theme::LiveAppearance::new();
        appearance.drawable.set(Backdrop::Blurred);
        appearance.apply(
            AppearanceSettings {
                look: theme::Look::Dusk,
                backdrop: Backdrop::Blurred,
                kumo_rate: kumochi_protocol::message::KumoRate::Balanced,
                ..AppearanceSettings::default()
            },
            None,
        );
        for (after, choice) in GROUNDS.take() {
            spawn(async move {
                timer(Duration::from_millis(after)).await;
                match choice {
                    Choice::Saved(saved) => appearance.apply(saved, None),
                    Choice::Drawable(most) => appearance.drawable.set(most),
                }
            });
        }
        let backdrop =
            theme::backdrop(move || appearance.saved.get().backdrop, appearance.drawable);
        view().child(card::ground(reveal, backdrop))
    }
}

/// The open peek on a placed dock, as the dock's view mounts it.
struct Peek;

thread_local! {
    static QUIET_REPLY_FRAME: Cell<Option<u32>> = const { Cell::new(None) };
}

fn appearance_changes() -> nsh_core::element::Signal<AppearanceSettings> {
    let appearance = signal(AppearanceSettings::default());
    for (after, style) in STYLES.take() {
        if after == 0 {
            appearance.update(|saved| saved.kumo_style = style);
            continue;
        }
        spawn(async move {
            timer(Duration::from_millis(after)).await;
            appearance.update(|saved| saved.kumo_style = style);
        });
    }
    for (after, kumo_rate) in RATES.take() {
        spawn(async move {
            timer(Duration::from_millis(after)).await;
            appearance.update(|saved| saved.kumo_rate = kumo_rate);
        });
    }
    appearance
}

impl Component for Peek {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let changes = PLACEMENTS.take();
        let (initial, later) = match changes.split_first() {
            Some((&(0, initial), later)) => (initial, later),
            _ => (Some(open()), changes.as_slice()),
        };
        let geometry = signal(initial);
        for &(after, placed) in later {
            spawn(async move {
                timer(Duration::from_millis(after)).await;
                geometry.set(placed);
            });
        }
        let live = signal(Told::only(Facts::READY));
        let appearance = appearance_changes();
        if let Some(frame) = QUIET_REPLY_FRAME.take() {
            let quiet = Facts {
                voice: kumochi_shell_core::presence::kumo::Voice::Off,
                ..Facts::READY
            };
            live.set(Told::only(quiet));
            spawn(async move {
                timer(FRAME * frame).await;
                live.set(Told::only(Facts {
                    reply_expression: Some(kumochi_protocol::message::ReplyMood::Excited),
                    ..quiet
                }));
            });
        }
        let heard = signal_with(VoiceLevel::default(), SignalEquals::Never);
        for (after, level) in HEARD.take() {
            if after == 0 {
                heard.set(level);
                continue;
            }
            spawn(async move {
                timer(Duration::from_millis(after)).await;
                heard.set(level);
            });
        }
        let preset = PRESET.take();
        let reveal = Reveal::new(geometry, preset);
        if WATCH_PANEL.take() {
            effect(move || PANEL_OPACITY.set(reveal.composer_frame().map_or(0.0, |f| f.opacity)));
        }
        let facts = displayed_facts(live, reveal, preset);
        if preset.is_some_and(|p| p.bar) {
            effect(move || BAR_FACTS.set(facts.get()));
        }
        let copy = signal(PEEK_COPY.take().unwrap_or_else(|| PeekCopy {
            status: Mood::Failed.word(),
            first: "Test failure".into(),
            second: "Retry".into(),
            action: Some(Action::Retry(7)),
            destructive: true,
            ..PeekCopy::default()
        }));
        if preset.is_none() {
            spawn(async move {
                timer(Duration::from_millis(1500)).await;
                copy.set(PeekCopy::default());
            });
        }
        let chords = signal(CHORDS_BEFORE.take());
        for after in CHORDS.take() {
            spawn(async move {
                timer(Duration::from_millis(after)).await;
                chords.update(|count| *count += 1);
            });
        }
        let ground = card::ground(reveal, computed(|| Backdrop::Solid));
        let root = if WATCH_EYES.take() {
            crate::ui::attention::watch(view(), appearance, reveal.panel_pointer)
                .child(theme::secret_input())
        } else {
            view()
        };
        root.child(ground).children(on_peek(
            facts,
            geometry,
            preset,
            reveal,
            copy,
            appearance,
            |offer| {
                drop(OFFER.replace(offer));
            },
            (heard, VoiceLevel::default()),
            chords,
            KumoPull::default(),
        ))
    }
}

/// Welcome's Voice step Kumo, listening.
struct Welcome;

impl Component for Welcome {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        listening_face(
            || true,
            signal_with(VoiceLevel::default(), SignalEquals::Never),
            signal(AppearanceSettings::default()),
        )
    }
}

/// The pop-out window's header Kumo: ready, then thinking from `THINKS_AFTER`.
struct WindowHeader;

const THINKS_AFTER: Duration = Duration::from_secs(5);

impl Component for WindowHeader {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let live = signal(Told::only(Facts::READY));
        spawn(async move {
            timer(THINKS_AFTER).await;
            let thinking = Preset::parse("thinking").expect("a state");
            live.set(thinking.facts_at_mount(nsh_core::time::now()));
        });
        header_face(
            HeaderKumo {
                facts: computed(move || live.get()),
                spoken: VoiceLevel::default(),
            },
            signal(AppearanceSettings::default()),
            signal_with(VoiceLevel::default(), SignalEquals::Never),
        )
    }
}

/// The placed dock with its peek open.
fn open() -> DockGeometry {
    let desktop = [0, 0, 1600, 900];
    DockGeometry::new(Position::TopCenter, desktop, 1.0, Some(Visibility::Open))
        .expect("the desktop fits it")
}

/// The mounted peek, its clock and the time of its last frame.
struct Mounted {
    core: Core<ApproxTextEngine>,
    clock: Clock,
    _time: ClockGuard,
    at: Instant,
}

/// Mounts the peek on a clock that moves only with `step`: the mount and what it committed.
fn mount(preset: &str, changes: &[u64]) -> (Mounted, Vec<MountItem>) {
    let changes = changes
        .iter()
        .enumerate()
        .map(|(i, &ms)| {
            (
                ms,
                Some(DockGeometry {
                    visibility: Some(if i % 2 == 1 {
                        Visibility::Open
                    } else {
                        Visibility::Rest
                    }),
                    ..open()
                }),
            )
        })
        .collect();
    mount_placed(preset, changes)
}

fn mount_placed(
    preset: &str,
    changes: Vec<(u64, Option<DockGeometry>)>,
) -> (Mounted, Vec<MountItem>) {
    mount_after_launch(preset, changes, Duration::ZERO)
}

fn mount_after_launch(
    preset: &str,
    changes: Vec<(u64, Option<DockGeometry>)>,
    startup: Duration,
) -> (Mounted, Vec<MountItem>) {
    PLACEMENTS.set(changes);
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    // An hour ahead of the system's clock, so a step that read that one comes before the mount.
    clock.advance_to(clock.now() + Duration::from_secs(3600));
    let time = clock.enter();
    PRESET.set(Preset::parse(preset));
    clock.advance_to(clock.now() + startup);
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(theme::tokens().expect("the theme reads"));
    if let Some(hz) = REFRESH_HZ.take() {
        let mut primary = Display::default();
        primary.id = DisplayId::from_name(b"primary");
        primary.primary = true;
        primary.refresh_rate = Some(hz);
        core.set_displays(vec![primary].into());
    }
    core.mount_root(&Root::new::<Peek>(|| ()));
    let items = core.commit().map_or_default(|batch| batch.items);
    let items = drawn(&mut core, items);
    let at = clock.now();
    let mounted = Mounted {
        core,
        clock,
        _time: time,
        at,
    };
    (mounted, items)
}

/// The renderer's first frame for each new layer in `items`, as the platform reports it, and what
/// that committed after them.
fn drawn(core: &mut Core<ApproxTextEngine>, mut items: Vec<MountItem>) -> Vec<MountItem> {
    if !DRAWS.get() {
        return items;
    }
    let mut ready = false;
    for item in &items {
        if let MountItem::Shader {
            id,
            layer: Some(layer),
        } = item
            && let Some(payload) = core.shader_first_frame(*id, layer.source_revision)
        {
            ready |= core.component_event(*id, EventKind::Ready, &payload);
        }
    }
    if ready {
        items.extend(core.commit().map_or_default(|batch| batch.items));
    }
    items
}

/// The cloud's shader and the revision of its source, from the commit that mounted it.
fn cloud_layer(items: &[MountItem]) -> (nsh_core::NodeId, u64) {
    let [layer] = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Shader {
                id,
                layer: Some(layer),
            } => Some((*id, layer.source_revision)),
            _ => None,
        })
        .collect::<Vec<_>>()[..]
    else {
        panic!("one shader layer mounted");
    };
    layer
}

struct CloudFloor {
    chain: Vec<(nsh_core::NodeId, [f32; 2])>,
    local: Option<[f32; 2]>,
}

impl CloudFloor {
    fn new(items: &[MountItem]) -> Self {
        let (id, _) = cloud_layer(items);
        let parent_of = |id| {
            items.iter().find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == id => Some(*parent),
                _ => None,
            })
        };
        let chain = std::iter::successors(Some(id), |&id| parent_of(id))
            .map(|id| (id, [0.0; 2]))
            .collect();
        let mut floor = Self { chain, local: None };
        floor.update(items);
        floor
    }

    fn update(&mut self, items: &[MountItem]) -> Option<[f32; 2]> {
        for item in items {
            match item {
                MountItem::Frame { id, frame } => {
                    if let Some((_, origin)) = self.chain.iter_mut().find(|(node, _)| id == node) {
                        *origin = [frame.origin.x.0, frame.origin.y.0];
                    }
                }
                MountItem::Shader {
                    id,
                    layer: Some(layer),
                } if *id == self.chain[0].0 => {
                    self.local = Some([32, 33].map(|i| f32::from_bits(layer.uniforms[i])));
                }
                MountItem::Delete { id } if self.chain.iter().any(|(node, _)| id == node) => {
                    self.local = None;
                }
                _ => {}
            }
        }
        self.local.map(|floor| {
            self.chain
                .iter()
                .fold(floor, |[x, y], (_, [left, top])| [x + left, y + top])
        })
    }
}

fn mounted_floor(cloud: &mut Option<CloudFloor>, items: &[MountItem]) -> Option<[u32; 2]> {
    if cloud.is_none()
        && items
            .iter()
            .any(|i| matches!(i, MountItem::Shader { layer: Some(_), .. }))
    {
        *cloud = Some(CloudFloor::new(items));
    }
    cloud
        .as_mut()?
        .update(items)
        .map(|point| point.map(f32::to_bits))
}

impl Mounted {
    fn finish_fade(&mut self) -> Vec<MountItem> {
        assert!(self.step_by(Duration::ZERO).is_empty(), "start at zero");
        let halfway = self.step_by(Duration::from_millis(60));
        assert_eq!(layers(&halfway), [], "the pose holds during the fade");
        self.step_by(Duration::from_millis(60))
    }

    fn finish_still(&mut self, first: &[MountItem]) {
        let (id, _) = cloud_layer(first);
        let pieces = plain_pieces(first, id);
        for _ in 0..2 {
            assert!(self.step().is_empty(), "wait through the first refresh");
        }
        let shaded = self.step();
        assert_eq!(layers(&shaded), [], "no new shader");
        assert!(
            !shaded.iter().any(|i| matches!(i, MountItem::Create { .. })),
            "the handoff only removes views"
        );
        for piece in pieces {
            assert!(self.core.measure(piece).is_none(), "plain piece {piece}");
        }
    }

    /// A display frame's time passes: the frame comes if the view asked for one, due timers
    /// fire, and what that committed comes back.
    fn step(&mut self) -> Vec<MountItem> {
        self.step_by(FRAME)
    }

    /// One refresh of a display at `refresh`, as time passes: timers due before it fire first,
    /// then its frame comes if the view asked for one. Whether it had asked, the fine timers held
    /// at the refresh, and what committed.
    fn refresh(&mut self, refresh: Duration) -> (bool, usize, Vec<MountItem>) {
        let vsync = self.at + refresh;
        while let Some(due) = self.core.next_task_timer().filter(|&due| due < vsync) {
            self.clock.advance_to(due.max(self.at));
            self.core.run_component_tasks();
        }
        self.at = vsync;
        self.clock.advance_to(vsync);
        let asked = self.core.wants_frame();
        let held = fine_held();
        if asked {
            self.core.run_frame(vsync);
        }
        self.core.run_component_tasks();
        let items = self.core.commit().map_or_default(|batch| batch.items);
        (asked, held, drawn(&mut self.core, items))
    }

    fn step_by(&mut self, gap: Duration) -> Vec<MountItem> {
        self.at += gap;
        self.clock.advance_to(self.at);
        if self.core.wants_frame() {
            self.core.run_frame(self.at);
        }
        self.core.run_component_tasks();
        let items = self.core.commit().map_or_default(|batch| batch.items);
        drawn(&mut self.core, items)
    }
}

#[test]
fn a_still_peek_switches_all_six_programs_without_opening_it_again() {
    let styles = [
        KumoStyle::Relief,
        KumoStyle::Solid,
        KumoStyle::Cotton,
        KumoStyle::CottonOutline,
        KumoStyle::Skylight,
        KumoStyle::Current,
    ];
    STYLES.set(
        (1..)
            .zip(styles)
            .map(|(n, style)| (n * 500, style))
            .collect(),
    );
    let (mut peek, first) = mount("ready:still", &[]);
    let program = |items: &[MountItem]| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Shader {
                    layer: Some(layer), ..
                } => Some((layer.shader.hash(), layer.uniforms.len())),
                _ => None,
            })
            .expect("new drawing")
    };
    let initial = program(&first);
    peek.finish_still(&first);
    let mut seen = vec![initial.0];
    for style in styles {
        let items = peek.step_by(Duration::from_millis(500));
        let next = program(&items);
        let first = layers(&items)
            .into_iter()
            .flatten()
            .next()
            .expect("first pose");
        assert_eq!(
            f32::from_bits(first[4]).abs() < 0.001,
            style == KumoStyle::Skylight
        );
        if style == KumoStyle::Current {
            assert_eq!(next, initial);
        } else {
            assert!(!seen.contains(&next.0), "{style:?}");
            seen.push(next.0);
            assert_eq!(next.1, initial.1);
        }
    }
}

#[test]
fn a_cold_skylight_peek_uses_its_own_body_color_before_the_shader_arrives() {
    DRAWS.set(false);
    STYLES.set(vec![(0, KumoStyle::Skylight)]);
    let (_peek, first) = mount("ready", &[]);
    let pieces = plain_pieces(&first, cloud_layer(&first).0);
    let colors = first.iter().filter_map(|item| match item {
        MountItem::ViewStyle { id, style } if pieces.contains(id) => Some(style.background_color.0),
        _ => None,
    });
    assert_eq!(colors.filter(|&color| color == 0xbad8_edff).count(), 4);
}

#[test]
fn a_fixed_face_looks_from_its_new_position_after_only_its_parent_moves() {
    use nsh_core::desktop::{WindowPlacement, WindowState};
    use nsh_core::element::{Environment, JsEvent, Styled, point, px};
    use nsh_core::{Bounds, EventPayload, MouseEvent};

    struct Moved;
    impl Component for Moved {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let appearance = signal(AppearanceSettings {
                kumo_style: KumoStyle::Skylight,
                ..AppearanceSettings::default()
            });
            let left = signal(0.0);
            spawn(async move {
                timer(Duration::from_secs(1)).await;
                left.set(300.0);
            });
            crate::ui::attention::watch_window(view(), appearance)
                .size_full()
                .child(
                    view()
                        .absolute()
                        .w(px(180.0))
                        .style_with(move |s| s.left(px(left.get())))
                        .child(super::view::about_face(
                            || true,
                            appearance,
                            signal_with(VoiceLevel::default(), SignalEquals::Never),
                        )),
                )
        }
    }

    let size = Size::new(Points(540.0), Points(400.0));
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let time = clock.enter();
    let mut core = Core::new(ApproxTextEngine, size);
    let mut window = WindowState::new(
        Bounds::new(point(Points(0.0), Points(0.0)), size),
        WindowPlacement::default(),
    );
    window.focused = true;
    core.set_environment(Environment {
        window_state: Some(window),
        ..Environment::default()
    });
    core.set_tokens(theme::tokens().expect("the theme reads"));
    core.mount_root(&Root::new::<Moved>(|| ()));
    let first = core.commit().expect("mount").items;
    let first = drawn(&mut core, first);
    let mut events = Vec::new();
    core.take_events(&mut events);
    for event in events {
        if let JsEvent::Event(id, EventKind::Layout, payload) = event {
            core.component_event(id, EventKind::Layout, &payload);
        }
    }
    let root = first
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseMove) => Some(*id),
            _ => None,
        })
        .expect("root hears movement");
    let id = cloud_layer(&first).0;
    let mut face = Mounted {
        core,
        at: clock.now(),
        clock,
        _time: time,
    };
    let aim = |face: &mut Mounted, x| {
        let mut mouse = MouseEvent::default();
        mouse.page_position = point(Points(x), Points(82.0));
        assert!(
            face.core
                .component_event(root, EventKind::MouseMove, &EventPayload::Mouse(mouse))
        );
        let pose = (0..36)
            .flat_map(|_| layers(&face.step()))
            .flatten()
            .last()
            .expect("look");
        f32::from_bits(pose[36])
    };
    let before = face.core.measure(id).expect("first position");
    assert!(aim(&mut face, 235.0) > 0.2);
    face.step_by(Duration::from_millis(600));
    let after = face.core.measure(id).expect("same mounted face");
    assert_eq!(after.frame, before.frame);
    assert!(after.page.x.0 > before.page.x.0 + 290.0);
    assert!(aim(&mut face, 245.0) < -0.2);
}

#[test]
fn a_new_drawing_can_load_after_the_device_refuses_the_previous_one() {
    STYLES.set(vec![(500, KumoStyle::CottonOutline)]);
    DRAWS.set(false);
    let (mut peek, first) = mount("ready:still", &[]);
    let (id, revision) = cloud_layer(&first);
    let payload = peek
        .core
        .shader_pipeline_refused(id, revision)
        .expect("refusal");
    assert!(peek.core.component_event(id, EventKind::Error, &payload));
    assert!(
        peek.step()
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id: old } if *old == id))
    );
    let next = peek.step_by(Duration::from_millis(500));
    let (changed, _) = cloud_layer(&next);
    assert_ne!(changed, id);
}

#[test]
fn a_refused_skylight_draws_still_paths_and_stops_asking_for_frames() {
    STYLES.set(vec![(0, KumoStyle::Skylight)]);
    DRAWS.set(false);
    let (mut peek, first) = mount("working", &[]);
    let (id, revision) = cloud_layer(&first);
    let payload = peek
        .core
        .shader_pipeline_refused(id, revision)
        .expect("refusal");
    assert!(peek.core.component_event(id, EventKind::Error, &payload));
    let still = peek.step();
    assert!(still.iter().any(|item| matches!(item,
        MountItem::Canvas { drawing, .. } if !drawing.ops.is_empty()
    )));
    assert!(
        still
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id: old } if *old == id))
    );
    peek.step_by(Duration::from_secs(1));
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
}

#[test]
fn moving_skylight_reuses_the_one_layer_budget_and_sleeps_in_the_background() {
    use nsh_core::element::Environment;
    use nsh_core::platform::Lifecycle;

    STYLES.set(vec![(20, KumoStyle::Skylight)]);
    let (mut peek, _) = mount("working", &[]);
    for _ in 0..120 {
        peek.step();
    }
    let mut last = None;
    for step in 0..60 {
        let before = counting::made();
        let items = peek.step();
        let made = counting::made() - before;
        assert!(made <= BUDGET, "step {step} made {made}");
        let [Some(words)] = &layers(&items)[..] else {
            panic!("one changed shader layer");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(words.len(), 76);
        assert_ne!(last.replace(words[38]), Some(words[38]));
    }
    peek.core.set_environment(Environment {
        lifecycle: Lifecycle::Background,
        ..Environment::default()
    });
    let [Some(still)] = &layers(&peek.step())[..] else {
        panic!("Working rests in the background");
    };
    assert!(peek.step_by(Duration::from_secs(1)).is_empty());
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
    peek.core.set_environment(Environment::default());
    assert!(layers(&peek.step()).is_empty(), "same pose on resume");
    let [Some(next)] = &layers(&peek.step())[..] else {
        panic!("Working must move on the next frame");
    };
    assert_eq!(still[38], 0);
    let phase = f32::from_bits(next[38]);
    let elapsed = (FRAME * 2).as_secs_f32();
    assert!((phase - elapsed * std::f32::consts::TAU / 17.5).abs() < 1e-6);
}

#[test]
fn a_background_dock_suspends_the_cotton_timer_and_resumes_when_seen() {
    use nsh_core::element::Environment;
    use nsh_core::platform::Lifecycle;

    STYLES.set(vec![(20, KumoStyle::Cotton)]);
    let (mut peek, _) = mount("ready", &[]);
    for _ in 0..60 {
        peek.step();
    }
    let moving = |peek: &mut Mounted| {
        (0..12).any(|_| {
            layers(&peek.step())
                .into_iter()
                .flatten()
                .any(|sent| f32::from_bits(sent[38]) > 0.0)
        })
    };
    assert!(moving(&mut peek));
    peek.core.set_environment(Environment {
        lifecycle: Lifecycle::Background,
        ..Environment::default()
    });
    peek.step();
    assert!(!moving(&mut peek));
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
    peek.core.set_environment(Environment::default());
    assert!(moving(&mut peek));
}

#[test]
fn the_docked_face_turns_inside_chat_and_shuts_its_eyes_even_when_still() {
    use nsh_core::desktop::{WindowPlacement, WindowState};
    use nsh_core::element::{Environment, point};
    use nsh_core::{Bounds, EventPayload, MouseEvent, ViewKind};

    STYLES.set(vec![(20, KumoStyle::Solid)]);
    WATCH_EYES.set(true);
    let panel = DockGeometry {
        panel: Some(1),
        ..open()
    };
    let (mut peek, first) = mount_placed("ready", vec![(0, Some(panel))]);
    let root = first
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseMove) => Some(*id),
            _ => None,
        })
        .expect("the panel listens for pointer movement");
    let field = first
        .iter()
        .find_map(|item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            } => Some(*id),
            _ => None,
        })
        .expect("a key field");
    let mut state = WindowState::new(
        Bounds::new(
            point(Points(160.0), Points(240.0)),
            Size::new(Points(520.0), Points(600.0)),
        ),
        WindowPlacement::default(),
    );
    state.focused = true;
    let environment = |reduce_motion| Environment {
        window_state: Some(state),
        reduce_motion,
        ..Environment::default()
    };
    peek.core.set_environment(environment(false));
    for _ in 0..90 {
        peek.step();
    }
    let mut mouse = MouseEvent::default();
    mouse.page_position = point(Points(390.0), Points(50.0));
    assert!(
        peek.core
            .component_event(root, EventKind::MouseMove, &EventPayload::Mouse(mouse))
    );
    let turned = (0..40)
        .flat_map(|_| layers(&peek.step()))
        .flatten()
        .last()
        .expect("a turn");
    assert!(f32::from_bits(turned[36]) > 0.25);
    peek.core.set_environment(environment(true));
    for _ in 0..20 {
        peek.step();
    }
    for (kind, closed) in [(EventKind::Focus, true), (EventKind::Blur, false)] {
        assert!(peek.core.component_event(field, kind, &EventPayload::None));
        let sent = layers(&peek.step())
            .into_iter()
            .flatten()
            .last()
            .expect("eye pose");
        for i in [7, 15] {
            assert_eq!(f32::from_bits(sent[i]) < 0.02, closed);
        }
        assert_eq!(sent[36], 0.0_f32.to_bits());
        assert!(!peek.core.wants_frame());
    }
}

#[test]
fn a_mounted_kumo_uses_live_rate_changes_without_animating_quiet() {
    let refresh = Duration::from_nanos(6_944_444);
    REFRESH_HZ.set(Some(144.0));
    let windows = |frame| match frame {
        300..=443 => Some(0),
        490..=633 => Some(1),
        691..=834 => Some(2),
        _ => None,
    };
    // In focus, Balanced sends the renderer a new pose on every 144 Hz refresh, as Uncapped does.
    RATES.set(vec![(3200, KumoRate::Uncapped), (4500, KumoRate::Balanced)]);
    let (mut focused, _) = mount("working", &[]);
    let mut writes = [0; 3];
    for frame in 1..=834 {
        let stepped = focused
            .step_by(refresh)
            .iter()
            .any(|item| matches!(item, MountItem::Shader { layer: Some(_), .. }));
        if let Some(window) = windows(frame) {
            writes[window] += usize::from(stepped);
        }
    }
    assert_eq!(writes, [144, 144, 144]);
    drop(focused);

    // Ambient, where the live rate changes what it asks for: Balanced the refresh before each
    // drawn one and that one (72 of 144), Uncapped every refresh. Asks, not shader writes, since a
    // pose equal to the last writes nothing.
    REFRESH_HZ.set(Some(144.0));
    RATES.set(vec![(3200, KumoRate::Uncapped), (4500, KumoRate::Balanced)]);
    let (mut working, _) = mount("working:ambient", &[]);
    let mut asks = [0; 3];
    for frame in 1..=834 {
        let (asked, _, _) = working.refresh(refresh);
        if let Some(window) = windows(frame) {
            asks[window] += usize::from(asked);
        }
    }
    assert_eq!(asks, [72, 144, 72]);
    drop(working);

    RATES.set(vec![(2500, KumoRate::Uncapped)]);
    let (mut quiet, first) = mount("quiet", &[]);
    let still = layers(&first).remove(0).expect("a quiet face");
    let mut updates = [0; 2];
    for frame in 1..=400 {
        let items = quiet.step_by(refresh);
        for sent in layers(&items).into_iter().flatten() {
            assert_eq!(sent[..40], still[..40], "only the trail moves");
            assert_eq!(sent[52..], still[52..]);
            match frame {
                144..=287 => updates[0] += 1,
                380..=399 => updates[1] += 1,
                _ => {}
            }
        }
    }
    assert!((1..=24).contains(&updates[0]));
    assert_eq!(updates[1], 20, "uncapped");
}

#[test]
fn a_capped_kumo_asks_for_two_refreshes_a_frame_and_holds_fine_timers_only_between_them() {
    let refresh = Duration::from_nanos(6_944_444);
    REFRESH_HZ.set(Some(144.0));
    let (mut working, _) = mount("working:ambient", &[]);
    let mut asked = Vec::new();
    for frame in 1..=443 {
        let (asking, held, _) = working.refresh(refresh);
        if frame >= 300 {
            assert_eq!(held, usize::from(!asking), "refresh {frame}");
            if asking {
                asked.push(frame);
            }
        }
    }
    // Balanced ambient draws every fourth refresh at 144 Hz (36 a second), asks for the refresh
    // before each drawn one and no other, and holds fine timers on exactly the refreshes it waits
    // through. Shader writes would undercount the frames: a pose equal to the last writes nothing.
    // In focus it draws every refresh, so it asks for each.
    let first = asked[0];
    let pairs: Vec<u32> = (0..36)
        .flat_map(|n| [first + 4 * n, first + 4 * n + 1])
        .collect();
    assert_eq!(asked, pairs);
    drop(working);

    REFRESH_HZ.set(Some(144.0));
    let (mut ready, _) = mount("ready", &[]);
    ready.finish_fade();
    let blink = ready.at + Duration::from_millis(3600);
    for _ in 0..300 {
        ready.refresh(refresh);
    }
    // The trail wakes before the blink without holding fine timers or pushing the blink back.
    assert!(!ready.core.wants_frame());
    assert!(ready.core.next_task_timer().is_some_and(|at| at < blink));
    while ready.at + refresh < blink {
        ready.refresh(refresh);
    }
    assert_eq!(ready.core.next_task_timer(), Some(blink));
    assert_eq!(fine_held(), 0);
}

/// The uniform buffers the renderer was sent, one per shader item.
fn layers(items: &[MountItem]) -> Vec<Option<Vec<u32>>> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Shader { layer, .. } => {
                Some(layer.as_ref().map(|layer| layer.uniforms.to_vec()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_mounted_lid_reversal_adds_weight_on_the_peek_not_the_docked_header() {
    let peek = open();
    let panel = DockGeometry {
        panel: Some(19),
        ..peek
    };
    for (geometry, width, height) in [
        (peek, 64.0_f32, 0x3ca2_a1a1),
        (panel, 40.0_f32, 0x3c46_9b67),
    ] {
        QUIET_REPLY_FRAME.set(Some(150));
        RATES.set(vec![(1, KumoRate::Uncapped)]);
        let (mut mounted, _) = mount_placed("", vec![(0, Some(geometry))]);
        for _ in 0..156 {
            mounted.step();
        }
        let [Some(words)] = &layers(&mounted.step())[..] else {
            panic!("one shader binding at the bend reversal");
        };
        assert_eq!(words[34], (width / 1.82).to_bits(), "placed width");
        assert_eq!([words[11], words[19]], [0xb9e0_8087; 2], "same bend");
        assert_eq!([words[7], words[15]], [height; 2], "{width} pt eye heights");
    }
}

/// The full hint at rest, word by word as its row lays it out, then the glance row it carries.
const HINT: [&str; 12] = [
    "Hold",
    "Ctrl",
    "+",
    "Alt",
    "to",
    "speak,",
    "double",
    "tap",
    "to",
    "write",
    "Voice on",
    "Example model",
];

/// The words mounted, in mount order.
fn texts(items: &[MountItem]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(&*text.text),
            _ => None,
        })
        .collect()
}

fn announcements(items: &[MountItem]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                command: Command::Announce(text),
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The inner light's centre, radius and rim in the last of `steps` steps that sent Kumo's words.
fn last_glow(peek: &mut Mounted, steps: usize) -> Option<[f32; 4]> {
    let mut glow = None;
    for _ in 0..steps {
        let words = layers(&peek.step()).into_iter().flatten();
        for layer in words.filter(|layer| layer.len() == 4 * 19) {
            let word = layer[4 * 6..4 * 7].iter().map(|bits| f32::from_bits(*bits));
            glow = <[f32; 4]>::try_from(word.collect::<Vec<_>>()).ok();
        }
    }
    glow
}

/// A listening Kumo's light follows the level the root holds: one set before Kumo mounted, then a
/// silent one in its place. Mutation: drop the effect that hands the stage the level.
#[test]
fn a_mounted_listening_kumo_s_light_follows_the_root_s_level() {
    let loud = VoiceLevel::default();
    loud.hear_for_tests(&[i16::MAX; 64]);
    HEARD.set(vec![(0, loud), (2500, VoiceLevel::default())]);
    let (mut peek, _) = mount("listening", &[]);
    // A second and a half on, the level has eased all the way in: the light's radius
    // grows by a quarter of Listening's level glow, 1.1, and the rim by six tenths of it.
    let opened = last_glow(&mut peek, 90).expect("Kumo drew on the open peek");
    let near = |got: f32, want: f32| (got - want).abs() < 1e-6;
    assert!(
        near(opened[2], 0.59 * 1.275) && near(opened[3], 1.66),
        "{opened:?}"
    );
    // Three seconds after the silent level came, it has eased all the way out.
    let silent = last_glow(&mut peek, 240).expect("Kumo kept drawing");
    assert!(near(silent[2], 0.59) && near(silent[3], 1.0), "{silent:?}");
}

/// A pipeline the device refuses on Welcome swaps the cloud for the plain body and both eyes, as
/// the peek's does. Mutation: drop Welcome's `on_error` wiring, or leave `refused` out of what its
/// face reads.
#[test]
fn a_refused_pipeline_on_welcome_swaps_the_cloud_for_the_plain_body_and_both_eyes() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(theme::tokens().expect("the theme reads"));
    core.mount_root(&Root::new::<Welcome>(|| ()));
    let first = core.commit().map_or_default(|batch| batch.items);
    let (id, revision) = cloud_layer(&first);
    let payload = core
        .shader_pipeline_refused(id, revision)
        .expect("Welcome's cloud listens for a refusal");
    assert!(core.component_event(id, EventKind::Error, &payload));
    let next = core.commit().map_or_default(|batch| batch.items);
    assert!(
        next.iter()
            .any(|item| matches!(item, MountItem::Delete { id: gone } if *gone == id)),
        "the cloud's shader view is deleted"
    );
    assert_eq!(layers(&next), Vec::<Option<Vec<u32>>>::new());
    let fills: Vec<_> = next
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewStyle { style, .. } if style.background_color.0 & 0xff != 0 => {
                Some(style.background_color)
            }
            _ => None,
        })
        .collect();
    let [body, rest @ .., left, right] = fills.as_slice() else {
        panic!("the plain pose is mounted in the commit after the refusal");
    };
    assert_eq!(rest, [*body; 3]);
    assert_eq!(left, right);
    assert_ne!(body, left);
}

#[test]
fn a_shader_refused_after_mount_shows_the_plain_body_and_both_eyes() {
    let (mut peek, first) = mount("ready", &[]);
    assert!(matches!(layers(&first).as_slice(), [Some(_)]));
    peek.core.set_environment(nsh_core::element::Environment {
        shaders: false,
        ..Default::default()
    });
    let next = peek.step();
    let fills: Vec<_> = next
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewStyle { style, .. } if style.background_color.0 & 0xff != 0 => {
                assert_eq!(style.opacity.to_bits(), 1.0_f32.to_bits());
                Some(style.background_color)
            }
            _ => None,
        })
        .collect();
    let [body, rest @ .., left, right] = fills.as_slice() else {
        panic!("the plain pose is mounted in the same commit as the refusal");
    };
    assert_eq!(rest, [*body; 3]);
    assert_eq!(left, right);
    assert_ne!(body, left);
}

/// The pop-out window's header Kumo is the shaded cloud, which sleeps at rest with no blink and
/// moves when the state changes (OSC-1734). Mutation: mount the still plain Kumo, read the input
/// in focus, or drop the facts from what it reads.
#[test]
fn the_window_header_s_kumo_is_shaded_sleeps_at_rest_and_follows_the_state() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let time = clock.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(theme::tokens().expect("the theme reads"));
    core.mount_root(&Root::new::<WindowHeader>(|| ()));
    let first = core.commit().map_or_default(|batch| batch.items);
    let first = drawn(&mut core, first);
    cloud_layer(&first);
    let at = clock.now();
    let mut header = Mounted {
        core,
        clock,
        _time: time,
        at,
    };
    header.step_by(Duration::ZERO);
    assert!(!header.core.wants_frame());
    assert_eq!(header.core.next_task_timer(), Some(at + THINKS_AFTER));
    let resting: usize = (0..290).map(|_| layers(&header.step()).len()).sum();
    assert_eq!(resting, 0, "a ready header draws nothing");
    let thinking = (0..30)
        .filter(|_| !layers(&header.step()).is_empty())
        .count();
    assert_eq!(thinking, 20, "thinking draws on each step after it starts");
}

fn shading(shader: u32, items: &[MountItem]) -> f32 {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == shader => Some(style.opacity),
            _ => None,
        })
        .expect("the shader's own opacity")
}

fn plain_pieces(items: &[MountItem], shader: u32) -> Vec<u32> {
    let parent = items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == shader => Some(*parent),
            _ => None,
        })
        .expect("the cloud's box");
    let cloud = subtree(items, [parent].into());
    let pieces: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewStyle { id, style }
                if cloud.contains(id) && style.background_color.0 & 0xff == 0xff =>
            {
                assert_eq!(style.opacity.to_bits(), 1.0_f32.to_bits(), "opaque piece");
                Some(*id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(pieces.len(), 6, "four opaque body pieces and both eyes");
    pieces
}

#[test]
fn losing_the_dock_mid_fade_does_not_finish_the_next_peek() {
    let (mut peek, first) = mount_placed(
        "quiet",
        vec![(0, Some(open())), (65, None), (100, Some(open()))],
    );
    let (old, _) = cloud_layer(&first);
    peek.step_by(Duration::ZERO);
    let halfway = peek.step_by(Duration::from_millis(60));
    assert!((shading(old, &halfway) - 0.5).abs() < 0.001);
    peek.step_by(Duration::from_millis(5));
    assert!(peek.core.measure(old).is_none());
    assert!(!peek.core.wants_frame());
    let again = peek.step_by(Duration::from_millis(35));
    let (new, _) = cloud_layer(&again);
    let pieces = plain_pieces(&again, new);
    assert_eq!(shading(new, &again).to_bits(), 0.0_f32.to_bits());
    peek.step_by(Duration::ZERO);
    let halfway = peek.step_by(Duration::from_millis(60));
    assert!((shading(new, &halfway) - 0.5).abs() < 0.001);
    assert!(pieces.iter().all(|id| peek.core.measure(*id).is_some()));
    let shaded = peek.step_by(Duration::from_millis(60));
    assert_eq!(shading(new, &shaded).to_bits(), 1.0_f32.to_bits());
    assert!(pieces.iter().all(|id| peek.core.measure(*id).is_none()));
}

#[test]
fn a_cold_peek_mounts_plain_art_with_the_shader_before_the_card_moves() {
    DRAWS.set(false);
    for (preset, moves) in [("quiet", true), ("quiet:still", false)] {
        let (mut peek, first) = mount(preset, &[0, 100]);
        assert!(layers(&first).is_empty(), "the resting bar has no shader");
        let mut shader = None;
        let mut widths = Vec::new();
        for _ in 0..24 {
            let items = peek.step();
            if shader.is_some() {
                assert!(
                    !items.iter().any(|i| matches!(i, MountItem::Create { .. })),
                    "no late mounts while the shader is pending"
                );
            }
            for words in layers(&items).into_iter().flatten() {
                shader.get_or_insert_with(|| {
                    let layer = cloud_layer(&items);
                    plain_pieces(&items, layer.0);
                    layer
                });
                widths.push(f32::from_bits(words[34]));
            }
        }
        assert_eq!(widths.windows(2).any(|w| w[1] > w[0]), moves, "{preset}");
        let (id, revision) = shader.expect("opening mounted the shader");
        let size = widths.last().expect("the opening has a body").to_bits();
        let payload = peek
            .core
            .shader_first_frame(id, revision)
            .expect("first shaded frame");
        assert!(peek.core.component_event(id, EventKind::Ready, &payload));
        for _ in 0..40 {
            let items = peek.step();
            for words in layers(&items).into_iter().flatten() {
                assert_eq!(words[34], size, "the first frame keeps its size");
            }
            assert!(
                !items.iter().any(|i| matches!(i, MountItem::Create { .. })),
                "the handoff must not mount anything new"
            );
            assert!(
                !items
                    .iter()
                    .any(|i| matches!(i, MountItem::Delete { id: gone } if *gone == id))
            );
        }
        assert_eq!(peek.core.next_task_timer().is_some(), moves, "{preset}");
        assert!(!peek.core.wants_frame());
    }
}

#[test]
fn a_card_that_leaves_mid_fade_travels_with_one_body() {
    let (mut peek, first) = mount("quiet", &[65]);
    let (id, _) = cloud_layer(&first);
    let pieces = plain_pieces(&first, id);
    peek.step_by(Duration::ZERO);
    let halfway = peek.step_by(Duration::from_millis(60));
    assert!((shading(id, &halfway) - 0.5).abs() < 0.001);
    let closing = peek.step_by(Duration::from_millis(5));
    let leaving = peek.step();
    assert!(!layers(&leaving).is_empty(), "the body is moving");
    assert!(closing.iter().chain(&leaving).any(|item| matches!(
        item,
        MountItem::ViewStyle { id: layer, style }
            if *layer == id && style.opacity.to_bits() == 0.0_f32.to_bits()
    )));
    assert!(pieces.iter().all(|id| peek.core.measure(*id).is_some()));
}

#[test]
fn chat_leaves_a_half_shaded_or_still_waiting_peek_plain_until_its_own_landing() {
    let mut panel = open();
    panel.panel = Some(11);
    for late in [true, false] {
        DRAWS.set(!late);
        let (mut peek, first) = mount_placed("quiet", vec![(65, Some(panel))]);
        let (id, _) = cloud_layer(&first);
        let pieces = plain_pieces(&first, id);
        peek.step_by(Duration::ZERO);
        let halfway = peek.step_by(Duration::from_millis(60));
        let mut opacity = shading(id, if late { &first } else { &halfway });
        assert!((opacity - if late { 0.0 } else { 0.5 }).abs() < 0.001);
        let mut last = 60;
        for ms in [65, 81, 97, 145, 215, 231, 247] {
            DRAWS.set(ms >= 81 || !late);
            let items = peek.step_by(Duration::from_millis(ms - last));
            last = ms;
            for item in &items {
                if let MountItem::ViewStyle { id: layer, style } = item
                    && *layer == id
                {
                    opacity = style.opacity;
                }
            }
            if ms == 65 && !late {
                assert!(opacity > 0.5, "placing Chat hasn't moved the picture yet");
            }
            if ms == 81 || ms == 215 {
                assert!(!layers(&items).is_empty(), "a new placement at {ms} ms");
            }
            if ms >= 81 {
                assert_eq!(
                    opacity.to_bits(),
                    0.0_f32.to_bits(),
                    "at {ms} ms, late {late}"
                );
            }
            assert!(pieces.iter().all(|id| peek.core.measure(*id).is_some()));
        }
        let halfway = peek.step_by(Duration::from_millis(60));
        assert!((shading(id, &halfway) - 0.5).abs() < 0.001);
        let shaded = peek.step_by(Duration::from_millis(60));
        assert_eq!(shading(id, &shaded).to_bits(), 1.0_f32.to_bits());
        assert!(pieces.iter().all(|id| peek.core.measure(*id).is_none()));
    }
}

#[test]
fn ready_during_travel_waits_two_frames_at_the_final_peek_or_chat_before_shading() {
    let mut rest = open();
    rest.visibility = Some(Visibility::Rest);
    let mut panel = open();
    panel.panel = Some(11);
    for (chat, ready) in [(false, 40), (true, 40), (true, 80)] {
        let mut changes = vec![(0, Some(rest)), (100, Some(open()))];
        if chat {
            changes.push((160, Some(panel)));
        }
        DRAWS.set(false);
        let (mut peek, _) = mount_placed("quiet", changes);
        peek.step_by(Duration::ZERO);
        let first = peek.step_by(Duration::from_millis(100));
        let (id, _) = cloud_layer(&first);
        let pieces = plain_pieces(&first, id);
        let land = if chat { 210 } else { 150 };
        let mut last = 0;
        for ms in [40, 60, 80, 100, land, land + 16, land + 32] {
            DRAWS.set(ms >= ready);
            let items = peek.step_by(Duration::from_millis(ms - last));
            last = ms;
            if ms == ready || ms == land {
                assert!(!layers(&items).is_empty(), "a new placement at {ms} ms");
            }
            let shaded = items.iter().any(|item| {
                matches!(
                    item,
                    MountItem::ViewStyle { id: layer, style } if *layer == id && style.opacity > 0.0
                )
            });
            assert!(!shaded, "shaded at {ms} ms, chat {chat}, Ready at {ready}");
            assert!(pieces.iter().all(|id| peek.core.measure(*id).is_some()));
        }
        let halfway = peek.step_by(Duration::from_millis(60));
        assert!((shading(id, &halfway) - 0.5).abs() < 0.001);
        let shaded = peek.step_by(Duration::from_millis(60));
        assert_eq!(shading(id, &shaded).to_bits(), 1.0_f32.to_bits());
        assert!(pieces.iter().all(|id| peek.core.measure(*id).is_none()));
    }
}

#[test]
fn the_still_peek_keeps_its_first_plain_body_until_two_frames_after_a_late_ready() {
    DRAWS.set(false);
    let (mut peek, first) = mount("quiet:still", &[]);
    let (id, revision) = cloud_layer(&first);
    let plain = plain_pieces(&first, id);
    assert_eq!(shading(id, &first).to_bits(), 0.0_f32.to_bits());
    peek.step_by(Duration::ZERO);
    assert!(peek.step_by(Duration::from_millis(499)).is_empty());
    assert!(peek.step_by(Duration::from_millis(1)).is_empty());
    let [Some(words)] = &layers(&first)[..] else {
        panic!("one shader");
    };
    let [x, y, unit] = [32, 33, 34].map(|i| f32::from_bits(words[i]));
    let origin = peek.core.measure(id).expect("shader").page;
    for (&piece, [across, up, half_w, half_h]) in plain
        .iter()
        .zip(kumochi_shell_core::presence::geometry::peek::KUMO_SILHOUETTE)
    {
        let body = peek.core.measure(piece).expect("plain body");
        let size = body.frame.size;
        let left = body.page.x.0 - origin.x.0;
        let top = body.page.y.0 - origin.y.0;
        let edges = [left, top, left + size.width.0, top + size.height.0];
        let shaded = [
            x + (across - half_w) * unit,
            y - (up + half_h) * unit,
            x + (across + half_w) * unit,
            y - (up - half_h) * unit,
        ];
        assert_eq!(edges, shaded.map(f32::round));
    }
    assert!(peek.step_by(Duration::from_secs(1)).is_empty());
    assert_eq!(peek.core.next_task_timer(), None);
    assert!(!peek.core.wants_frame());
    let payload = peek
        .core
        .shader_first_frame(id, revision)
        .expect("lateness is not a refusal");
    assert!(peek.core.component_event(id, EventKind::Ready, &payload));
    peek.core.run_component_tasks();
    let ready = peek.core.commit().map_or_default(|batch| batch.items);
    assert!(!ready.iter().any(|i| matches!(i, MountItem::Delete { .. })));
    assert_eq!(shading(id, &ready).to_bits(), 1.0_f32.to_bits());
    assert!(peek.step().is_empty(), "the first refresh still has a body");
    let shaded = peek.step();
    for piece in plain {
        assert!(
            shaded
                .iter()
                .any(|item| matches!(item, MountItem::Delete { id } if *id == piece))
        );
    }
    assert!(!shaded.iter().any(|item| match item {
        MountItem::Create { .. } | MountItem::Shader { .. } => true,
        MountItem::Delete { id: gone } => *gone == id,
        _ => false,
    }));
    assert!(peek.step_by(Duration::from_secs(1)).is_empty());
    assert_eq!(peek.core.next_task_timer(), None);
    assert!(!peek.core.wants_frame());
}

#[test]
fn the_plain_body_and_both_eyes_lift_with_the_shader() {
    DRAWS.set(false);
    let (peek, first) = mount("needs-you", &[]);
    let (id, _) = cloud_layer(&first);
    let plain = plain_pieces(&first, id);
    let [Some(words)] = &layers(&first)[..] else {
        panic!("one shader");
    };
    let [lift, floor, unit] = [2, 33, 34].map(|i| f32::from_bits(words[i]));
    assert!(lift * unit > 1.0, "Needs you lifts Kumo by a visible pixel");
    let origin = peek.core.measure(id).expect("shader").page.y.0;
    let body = kumochi_shell_core::presence::geometry::peek::KUMO_SILHOUETTE;
    let eyes = [4, 12].map(|i| std::array::from_fn(|j| f32::from_bits(words[i + j])));
    for (piece, [_, up, _, half_height]) in plain.into_iter().zip(body.into_iter().chain(eyes)) {
        let top = peek.core.measure(piece).expect("plain piece").page.y.0;
        let shaded = floor - (lift + up + half_height) * unit;
        assert_eq!(
            (top - origin).to_bits(),
            shaded.round().to_bits(),
            "plain top at {}, shaded top at {shaded}",
            top - origin
        );
    }
}

#[test]
fn the_late_peek_keeps_its_place_and_blinks_and_drifts_once_shaded() {
    DRAWS.set(false);
    let (mut peek, first) = mount("ready", &[]);
    let (id, revision) = cloud_layer(&first);
    assert_eq!(shading(id, &first).to_bits(), 0.0_f32.to_bits());
    let plain = plain_pieces(&first, id);
    let mut floor = None;
    let origin = mounted_floor(&mut floor, &first).expect("placed");
    let [Some(rest)] = &layers(&first)[..] else {
        panic!("one mounted Kumo");
    };
    for _ in 0..90 {
        let items = peek.step();
        assert_eq!(mounted_floor(&mut floor, &items), Some(origin));
    }
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
    let payload = peek
        .core
        .shader_first_frame(id, revision)
        .expect("same layer");
    assert!(peek.core.component_event(id, EventKind::Ready, &payload));
    peek.core.run_component_tasks();
    let ready = peek.core.commit().map_or_default(|batch| batch.items);
    assert_eq!(mounted_floor(&mut floor, &ready), Some(origin));
    assert!(ready.is_empty());
    for (ms, expected) in [(60, 0.5), (59, 119.0 / 120.0)] {
        let items = peek.step_by(Duration::from_millis(ms));
        assert!((shading(id, &items) - expected).abs() < 0.001);
        assert_eq!(mounted_floor(&mut floor, &items), Some(origin));
        assert!(
            layers(&items).is_empty(),
            "hold the still pose through the fade"
        );
        assert!(
            plain
                .iter()
                .all(|piece| peek.core.measure(*piece).is_some())
        );
    }
    assert_eq!(peek.core.next_task_timer(), None);
    let shaded = peek.step_by(Duration::from_millis(1));
    assert_eq!(shading(id, &shaded).to_bits(), 1.0_f32.to_bits());
    assert_eq!(mounted_floor(&mut floor, &shaded), Some(origin));
    assert!(
        plain
            .iter()
            .all(|piece| peek.core.measure(*piece).is_none())
    );
    let mut drifted = false;
    let mut blinked = false;
    for _ in 0..300 {
        let items = peek.step();
        assert_eq!(mounted_floor(&mut floor, &items), Some(origin));
        for words in layers(&items).into_iter().flatten() {
            assert_eq!(words[34], rest[34]);
            drifted |= words[40..52] != rest[40..52];
            blinked |= words[7] < rest[7] && words[15] < rest[15];
        }
    }
    assert!(drifted && blinked);
}

/// A pipeline the device refuses swaps the cloud for the plain body and both eyes, still, for the
/// rest of the mount. Mutation: drop `on_error`, or leave `refused` out of what the stage reads.
#[test]
fn a_refused_pipeline_shows_the_plain_body_and_both_eyes_for_the_rest_of_the_mount() {
    DRAWS.set(false);
    let (mut peek, first) = mount("working", &[]);
    let (id, revision) = cloud_layer(&first);
    let payload = peek
        .core
        .shader_pipeline_refused(id, revision)
        .expect("the cloud listens for a refusal");
    assert!(peek.core.component_event(id, EventKind::Error, &payload));
    let next = peek.step();
    assert!(
        next.iter()
            .any(|item| matches!(item, MountItem::Delete { id: gone } if *gone == id)),
        "the cloud's shader view is deleted, so the fills below are the fallback, not the underlay"
    );
    let fills: Vec<_> = next
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewStyle { style, .. } if style.background_color.0 & 0xff != 0 => {
                Some(style.background_color)
            }
            _ => None,
        })
        .collect();
    let [body, rest @ .., left, right] = fills.as_slice() else {
        panic!("the plain pose is mounted in the commit after the refusal");
    };
    assert_eq!(rest, [*body; 3]);
    assert_eq!(left, right);
    assert_ne!(body, left);
    let later: Vec<usize> = (0..120)
        .filter(|_| !layers(&peek.step()).is_empty())
        .collect();
    assert_eq!(later, Vec::<usize>::new(), "no shader mounts again");
    assert!(!peek.core.wants_frame(), "the plain Kumo is still");
}

/// A dimmed plain Kumo fades toward the ground by its opacity and stays opaque, so the card's
/// edge never shows through it (#997). The core draws Day here, on theme.json's light background.
/// Mutation: scale the fills toward black, as before OSC-1765, or fade the group's opacity.
#[test]
fn the_dimmed_plain_kumo_fades_toward_the_ground_and_stays_opaque() {
    const GROUND: [u8; 3] = [0xFA, 0xF9, 0xFF];
    let toward_ground = |fill: &[u8; 4], opacity: f32| -> [f32; 3] {
        std::array::from_fn(|i| {
            f32::from(fill[i]) * opacity + f32::from(GROUND[i]) * (1.0 - opacity)
        })
    };
    let near =
        |got: &[u8; 4], want: [f32; 3]| (0..3).all(|i| (f32::from(got[i]) - want[i]).abs() <= 1.0);
    let fills = |preset| {
        let (_, items) = mount(preset, &[]);
        let card = card_id(&items);
        let lines = lines_subtree(&items);
        items
            .iter()
            .filter_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id != card && !lines.contains(id) => {
                    assert_eq!(style.opacity.to_bits(), 1.0_f32.to_bits(), "{preset}");
                    let fill = style.background_color.0.to_be_bytes();
                    (fill[3] != 0).then_some(fill)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let ready = fills("ready:plain");
    assert_eq!(ready.len(), 6);
    assert_eq!(fills("listening:plain"), ready, "Listening keeps its ink");
    let quiet = fills("quiet:plain");
    let offline = fills("offline:plain");
    assert_eq!(quiet.len(), 6);
    assert_eq!(offline.len(), 6);
    for ((ready, quiet), offline) in ready.iter().zip(&quiet).zip(&offline) {
        assert_eq!([quiet[3], offline[3]], [255; 2]);
        let lightness = |fill: &[u8; 4]| fill[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
        assert!(lightness(quiet) > lightness(ready) && lightness(offline) > lightness(ready));
        assert!(
            near(quiet, toward_ground(ready, 0.8)),
            "{quiet:?} from {ready:?}"
        );
    }
    for (ready, offline) in ready[4..].iter().zip(&offline[4..]) {
        assert!(
            near(offline, toward_ground(ready, 0.5)),
            "Offline's eyes {offline:?}"
        );
    }
    // theme.json's light `kumo-mid`, #C9C3FA, fully greyed by the shader's cool grey, then half
    // over the ground.
    for body in &offline[..4] {
        assert!(
            near(body, [215.35, 214.85, 229.68]),
            "Offline's body {body:?}"
        );
    }
}

#[test]
fn a_moving_kumo_takes_a_frame_at_a_time_and_sends_the_renderer_one_new_layer_a_step() {
    let (mut peek, first) = mount("working", &[]);
    assert_eq!(texts(&first), ["Voice on", "Working", "Example model"]);
    let [Some(mut shown)] = <[_; 1]>::try_from(layers(&first)).expect("one shader view") else {
        panic!("the cloud has a layer to draw");
    };
    if let [Some(first_motion)] = layers(&peek.finish_fade()).as_slice() {
        shown.clone_from(first_motion);
    }
    for step in 0..20 {
        assert!(peek.core.wants_frame(), "step {step}");
        let items = peek.step();
        let [Some(next)] = <[_; 1]>::try_from(layers(&items)).expect("one layer a step") else {
            panic!("the cloud keeps its layer");
        };
        assert_eq!(items.len(), 1, "step {step}");
        assert_ne!(next, shown, "step {step}");
        shown = next;
    }
}

#[test]
fn the_renderer_gets_the_placement_words_at_the_expected_offsets() {
    let (_, first) = mount("working", &[]);
    let [Some(sent)] = <[_; 1]>::try_from(layers(&first)).expect("one shader view") else {
        panic!("the cloud has a layer to draw");
    };
    // `kumo.wgsl` reads 19 words of four numbers: the pose's eight, then `K`, `REACH` and the
    // three of `PUFF`, then the palette's five and the ground. The peek's Kumo is 64 points wide.
    let place = super::tests::place(open(), Some(64.0), 1.0, 0.0).expect("the peek holds Kumo");
    let [near, mid, far] = place.puffs;
    let placed = [place.k, [place.reach, 0.0, 0.0, 0.0], near, mid, far];
    assert_eq!(sent.len(), 4 * 19);
    assert_eq!(
        sent[4 * 8..4 * 13],
        placed
            .as_flattened()
            .iter()
            .map(|number| number.to_bits())
            .collect::<Vec<_>>()
    );
}

/// No warm-up mounts a shader beside the peek, so a settled Kumo mounts nothing after its first
/// commit and keeps no clock. Mutation: put the warm-up's point back.
#[test]
fn a_settled_kumo_mounts_nothing_more_and_has_no_clock() {
    let (mut peek, first) = mount("quiet:still", &[]);
    peek.finish_still(&first);
    assert_eq!(
        texts(&first),
        [
            "Double",
            "tap",
            "Ctrl",
            "+",
            "Alt",
            "to",
            "write",
            "Voice off",
            "Example model"
        ]
    );
    let drawn: Vec<(usize, Vec<bool>)> = (0..120)
        .filter_map(|step| {
            let items = peek.step();
            let layers = layers(&items).iter().map(Option::is_some).collect();
            (!items.is_empty()).then_some((step, layers))
        })
        .collect();
    assert_eq!(drawn, []);
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
}

/// An opening peek mounts Kumo and the card's words and lays them out in the turn that asks for
/// it, so nothing mounts or is first laid out while it moves. Mutations: mount the first line
/// once the words show; place Kumo once the picture has left the bar; give the surface its bounds
/// once the picture has.
#[test]
fn an_opening_peek_mounts_and_lays_out_before_it_moves() {
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..open()
    };
    let (mut peek, first) = mount_placed("ready", vec![(0, Some(rest)), (100, Some(open()))]);
    assert_eq!(texts(&first), [""; 0], "a resting dock keeps no words");
    assert_eq!(layers(&first), [], "nor a shader view");
    let settled = Size::new(Points(340.0), Points(92.0));
    // The ask's timer starts on the first step, a frame in, so it fires on the step whose refresh
    // is the first past 100 ms; nine more frames are the opening's 150 ms.
    let asked = usize::try_from(Duration::from_millis(100).as_nanos() / FRAME.as_nanos())
        .expect("small")
        + 1;
    let mut mounts = Vec::new();
    let mut laid_out = std::collections::HashSet::new();
    let mut late = Vec::new();
    let mut clip = None;
    let mut opened = None;
    for step in 0..30 {
        let items = peek.step();
        if items
            .iter()
            .any(|item| matches!(item, MountItem::Insert { .. }))
        {
            assert_eq!(texts(&items), HINT);
            assert!(
                matches!(layers(&items).as_slice(), [Some(_)]),
                "Kumo's shader view"
            );
            mounts.push(step);
        }
        for item in &items {
            if let MountItem::Frame { id, .. } = item
                && laid_out.insert(*id)
                && step > asked
            {
                late.push((step, *id));
            }
        }
        // The ground's settled frame, not that of the words' clip on the same bounds.
        clip = clip.or(items.iter().find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("Kumo") =>
            {
                Some(*id)
            }
            _ => None,
        }));
        let open = items.iter().any(|item| {
            matches!(item, MountItem::Frame { id, frame }
                if frame.size == settled && Some(*id) != clip)
        });
        if open && opened.is_none() {
            opened = Some(step);
        }
    }
    assert_eq!(mounts, [asked]);
    assert_eq!(late, [], "a view first laid out while the card moves");
    assert_eq!(opened, Some(asked + 9));
}

/// One step of an opening, read from what it committed.
#[derive(Clone, Copy, Debug)]
struct Uncovered {
    /// The words' opacity.
    words: f32,
    /// Whether the card's clip holds the first line's centre.
    centre: bool,
    /// Whether the first line is drawn.
    drawn: bool,
    /// Whether a reader is kept from the words' group and from the first line.
    unread: [bool; 2],
}

/// A dock at the bottom of the desktop opening its peek, a step at a time from the ask to the
/// settled card. Its card grows up from the bar, so the clip uncovers the first line from below.
fn bottom_opening() -> Vec<Uncovered> {
    use std::collections::HashMap;
    let bottom = |visibility| {
        let desktop = [0, 0, 1600, 900];
        DockGeometry::new(Position::BottomCenter, desktop, 1.0, Some(visibility))
            .expect("the desktop fits it")
    };
    let (mut peek, mut items) = mount_placed(
        "working",
        vec![
            (0, Some(bottom(Visibility::Rest))),
            (100, Some(bottom(Visibility::Open))),
        ],
    );
    let lines = catalog().with_app(Text::OpenApp);
    let (mut frames, mut parents) = (HashMap::new(), HashMap::new());
    let (mut opacity, mut unread) = (HashMap::new(), HashMap::new());
    let (mut words, mut canvas, mut line) = (None, None, None);
    let mut steps = Vec::new();
    while steps.len() < 10 {
        for item in &items {
            match item {
                MountItem::Insert { parent, child, .. } => {
                    parents.insert(*child, *parent);
                }
                MountItem::Frame { id, frame } => {
                    frames.insert(*id, *frame);
                }
                MountItem::ViewStyle { id, style } => {
                    opacity.insert(*id, style.opacity);
                }
                MountItem::ViewProps { id, props } => {
                    unread.insert(*id, props.accessibility.hidden);
                    match props.accessibility.label.as_deref() {
                        Some("Kumo") => words = Some(*id),
                        Some(label) if label == lines => canvas = Some(*id),
                        _ => {}
                    }
                }
                MountItem::Text { id, text, .. } if &*text.text == "Working" => line = Some(*id),
                _ => {}
            }
        }
        if let (Some(words), Some(canvas), Some(line)) = (words, canvas, line) {
            // The line's holder is the canvas's child above it.
            let mut holder = line;
            while parents[&holder] != canvas {
                holder = parents[&holder];
            }
            let top = |mut id: u32| {
                let mut y = 0.0;
                loop {
                    y += frames.get(&id).map_or(0.0, |frame| frame.origin.y.0);
                    match parents.get(&id) {
                        Some(parent) => id = *parent,
                        None => return y,
                    }
                }
            };
            let clip = top(words)..top(words) + frames[&words].size.height.0;
            let centre = top(line) + frames[&line].size.height.0 / 2.0;
            // A view that was sent no opacity is opaque, and one sent no flag is read.
            let opacity = |id| opacity.get(&id).copied().unwrap_or(1.0);
            let unread = |id| unread.get(&id).copied().unwrap_or(false);
            steps.push(Uncovered {
                words: opacity(words),
                centre: clip.contains(&centre),
                drawn: opacity(holder) > 0.0,
                unread: [unread(words), unread(holder)],
            });
        }
        items = peek.step();
    }
    steps
}

/// A first line mounted with the ask is drawn only once the words show and the card's clip has
/// passed its centre, so a card growing up from the bar never shows the line's lower half alone.
/// Mutation: draw the first line from its mount.
#[test]
fn a_bottom_docks_first_line_is_drawn_only_once_the_clip_has_passed_its_centre() {
    let steps = bottom_opening();
    assert!(
        steps.iter().any(|at| at.words > 0.0 && !at.centre),
        "the words show before the clip holds the line: {steps:?}"
    );
    for at in &steps {
        assert_eq!(at.drawn, at.words > 0.0 && at.centre, "{at:?}");
    }
    assert!(steps.last().is_some_and(|at| at.drawn));
}

/// A reader finds the peek's words only while they show, and its first line only while it is
/// drawn. Mutations: expose the first line from its mount; keep a reader from the words' group
/// only while no peek is asked for.
#[test]
fn a_reader_finds_a_bottom_docks_words_only_while_they_show() {
    let steps = bottom_opening();
    assert!(
        steps.first().is_some_and(|at| at.words <= 0.0),
        "the ask shows nothing yet"
    );
    for at in &steps {
        let shown = at.words > 0.0;
        assert_eq!(at.unread, [!shown, !(shown && at.centre)], "{at:?}");
    }
    assert_eq!(steps.last().map(|at| at.unread), Some([false, false]));
}

/// A panel asked for from the resting bar never shows the peek's words, so it mounts no first
/// line. Mutation: mount the first line whenever the card's lines mount.
#[test]
fn a_panel_asked_for_from_the_bar_mounts_no_first_line() {
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..open()
    };
    let panel = DockGeometry {
        panel: Some(19),
        ..rest
    };
    let (mut peek, _) = mount_placed("working", vec![(0, Some(rest)), (100, Some(panel))]);
    let (mut words, mut clouds) = (Vec::new(), 0);
    for _ in 0..30 {
        let items = peek.step();
        words.extend(texts(&items).into_iter().map(str::to_owned));
        clouds += layers(&items).iter().flatten().count();
    }
    assert!(clouds > 0, "the panel's Kumo mounted");
    assert_eq!(words, [""; 0]);
}

/// An ask mounts at once, so one withdrawn before its first frame takes that back: every view it
/// made goes, no frame or timer of its own is left, and the next ask mounts once more.
#[test]
fn an_ask_withdrawn_before_its_first_frame_takes_its_mount_back() {
    for preset in ["ready", "ready:still"] {
        let rest = DockGeometry {
            visibility: Some(Visibility::Rest),
            ..open()
        };
        let (mut peek, _) = mount_placed(
            preset,
            vec![
                (0, Some(rest)),
                (100, Some(open())),
                (105, Some(rest)),
                (400, Some(open())),
            ],
        );
        // The placements' timers start on the first step.
        peek.step();
        let start = peek.at;
        // A placement committed alone: its timer fires and no frame comes.
        let placed = |peek: &mut Mounted, ms: u64| {
            peek.at = start + Duration::from_millis(ms);
            peek.clock.advance_to(peek.at);
            peek.core.run_component_tasks();
            let items = peek.core.commit().map_or_default(|batch| batch.items);
            drawn(&mut peek.core, items)
        };
        let ids = |items: &[MountItem], made: bool| {
            items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Create { id, .. } if made => Some(*id),
                    MountItem::Delete { id, .. } if !made => Some(*id),
                    _ => None,
                })
                .collect::<std::collections::HashSet<u32>>()
        };
        let asked = placed(&mut peek, 100);
        assert_eq!(texts(&asked), HINT, "{preset}");
        assert!(matches!(layers(&asked).as_slice(), [Some(_)]), "{preset}");
        let withdrawn = placed(&mut peek, 105);
        assert_eq!(ids(&withdrawn, false), ids(&asked, true), "{preset}");
        assert!(!peek.core.wants_frame(), "{preset}");
        assert_eq!(
            peek.core.next_task_timer(),
            Some(start + Duration::from_millis(400)),
            "{preset}"
        );
        let again = placed(&mut peek, 400);
        assert_eq!(texts(&again), HINT, "{preset}");
        assert!(matches!(layers(&again).as_slice(), [Some(_)]), "{preset}");
    }
}

/// The chord's key-down mounts the warm-up's transparent point for a second, ahead of the peek it
/// may open. Mutation: drop the chord's warm-up.
#[test]
fn a_chord_s_key_down_draws_the_warm_up_point_for_one_second() {
    CHORDS.set(vec![200]);
    let (mut peek, first) = mount("quiet:still", &[]);
    peek.finish_still(&first);
    let drawn: Vec<(usize, Vec<bool>)> = (3..123)
        .filter_map(|step| {
            let items = peek.step();
            let layers = layers(&items).iter().map(Option::is_some).collect();
            (!items.is_empty()).then_some((step, layers))
        })
        .collect();
    // The chord's timer starts on the first step, a frame in, and step n's refresh is n + 1
    // frames in; a timer due before a refresh fires on its step.
    let on = |ms: u64| {
        let frames = Duration::from_millis(ms).as_nanos() / FRAME.as_nanos();
        usize::try_from(frames).expect("small") + 1
    };
    assert_eq!(drawn, [(on(200), vec![true]), (on(1200), vec![])]);
    assert_eq!(peek.core.next_task_timer(), None);
}

/// A peek mounted after a chord went down draws no warm-up for it. Mutation: act on any count
/// above zero.
#[test]
fn a_peek_mounted_after_a_chord_draws_no_warm_up_for_it() {
    CHORDS_BEFORE.set(1);
    let (mut peek, first) = mount("quiet:still", &[]);
    peek.finish_still(&first);
    let drawn = (0..120).filter(|_| !peek.step().is_empty()).count();
    assert_eq!(drawn, 0);
}

#[test]
fn a_closed_peek_leaves_no_frame_and_no_timer_behind() {
    let (mut peek, _) = mount("working", &[2000]);
    // The close's timer starts on the first step, so two seconds on is the 121st: moving until
    // then.
    for _ in 0..120 {
        peek.step();
    }
    assert!(peek.core.wants_frame());
    peek.step();
    assert!(peek.core.wants_frame(), "the return is visible");
    for _ in 0..40 {
        peek.step();
    }
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
    assert!(peek.step().is_empty());
}

#[test]
fn a_cold_start_cannot_spend_the_done_presets_visible_interval() {
    let (mut peek, first) = mount_after_launch("done:still", vec![], Duration::from_secs(10));
    assert_eq!(
        texts(&first),
        ["Voice on", "Done · Example task", "Example model"]
    );
    let end = peek.at + Duration::from_millis(1500);
    assert_eq!(
        texts(&peek.step_by(Duration::from_millis(1499))),
        Vec::<&str>::new()
    );
    assert_eq!(peek.core.next_task_timer(), Some(end));
    assert_eq!(texts(&peek.step_by(Duration::from_millis(1))), HINT);
}

#[test]
fn a_bar_preset_waits_for_the_pill_and_preserves_its_epoch_on_return() {
    let peek = open();
    let bar = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..peek
    };
    let (mut mounted, _) = mount_placed(
        "done:bar:still",
        vec![
            (0, None),
            (1700, Some(peek)),
            (2000, Some(bar)),
            (2300, Some(peek)),
            (4000, Some(bar)),
        ],
    );
    mounted.step_by(Duration::ZERO);
    assert_eq!(BAR_FACTS.get(), Told::UNLINKED);
    mounted.step_by(Duration::from_millis(1700));
    assert_eq!(BAR_FACTS.get(), Told::UNLINKED);
    mounted.step_by(Duration::from_millis(300));
    let done = BAR_FACTS.get();
    let start = mounted.at;
    let end = start + Duration::from_millis(1500);
    assert_eq!(done.facts.run, Run::Done(start));
    assert_eq!(done.then, Some((end, Facts::READY)));
    mounted.step_by(Duration::from_millis(300));
    mounted.step_by(Duration::from_millis(1700));
    assert_eq!(BAR_FACTS.get(), done);
    assert_eq!(done.at(mounted.at).mood(mounted.at), Mood::Ready);
}

#[test]
fn a_still_done_turns_ready_at_its_deadline_and_a_peek_closed_before_it_drops_the_timer() {
    let (mut peek, first) = mount("done:still", &[]);
    assert!(
        announcements(&first).is_empty(),
        "the shell announces an opening from the dock's window, not the framework's hidden host"
    );
    assert_eq!(
        texts(&first),
        ["Voice on", "Done · Example task", "Example model"]
    );
    let sentence = first
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, .. } if text.text == "Done · Example task" => Some(text),
            _ => None,
        })
        .expect("one sentence for the live region");
    let [state, detail] = sentence.spans.as_slice() else {
        panic!("the state and notice have their own ink");
    };
    assert_eq!(
        (
            state.end,
            detail.start,
            state.style.font_weight,
            detail.style.font_weight
        ),
        (4, 4, 600, 400)
    );
    assert_ne!(state.style.color, detail.style.color);
    // Done lasts a second and a half from the mount, and the 90th frame is the first past it.
    let ends = peek.at + Duration::from_millis(1500);
    for step in 0..89 {
        assert!(texts(&peek.step()).is_empty(), "step {step}");
    }
    assert_eq!(peek.core.next_task_timer(), Some(ends));
    let ready = peek.step();
    assert_eq!(texts(&ready), HINT);
    assert!(
        ready
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { props, .. }
            if props.accessibility.accessible == Some(true)
                && props.accessibility.label.as_deref()
                    == Some("Hold Ctrl + Alt to speak, double tap to write"))),
        "the hint is one element read as its sentence"
    );
    let row = ready
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref()
                    == Some("Hold Ctrl + Alt to speak, double tap to write") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the hint row");
    let column = ready
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == row => Some(*parent),
            _ => None,
        })
        .expect("the hint's column");
    let voice = ready
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if &*text.text == "Voice on" => Some(*id),
            _ => None,
        })
        .expect("the glance row's word");
    assert!(
        subtree(&ready, [column].into()).contains(&voice),
        "the glance row follows the hint in flow, so a wrapped hint pushes it down"
    );
    assert!(
        announcements(&ready).is_empty(),
        "the mounted polite region owns updates"
    );
    // The return fade ends before Done's deadline and takes its timer with it: none is left, and
    // nothing turns Ready.
    let (mut peek, _) = mount("done:still", &[1000]);
    for _ in 0..70 {
        peek.step();
    }
    assert_eq!(peek.core.next_task_timer(), None);
    for step in 70..95 {
        assert!(texts(&peek.step()).is_empty(), "step {step}");
    }
    assert_eq!(peek.core.next_task_timer(), None);
}

/// The peek's words, whose keycaps and dot are not Kumo's fills.
fn lines_subtree(items: &[MountItem]) -> std::collections::HashSet<u32> {
    let open = catalog().with_app(Text::OpenApp);
    let ids: std::collections::HashSet<u32> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Group
                    && props
                        .accessibility
                        .label
                        .as_deref()
                        .is_some_and(|label| label == open) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 1, "one canvas holds the peek's lines");
    subtree(items, ids)
}

/// The views under `ids`, by the inserts that mounted them.
fn subtree(
    items: &[MountItem],
    mut ids: std::collections::HashSet<u32>,
) -> std::collections::HashSet<u32> {
    loop {
        let before = ids.len();
        for item in items {
            if let MountItem::Insert { parent, child, .. } = item
                && ids.contains(parent)
            {
                ids.insert(*child);
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

fn card_id(items: &[MountItem]) -> u32 {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Frame { id, frame }
                if frame.size == Size::new(Points(340.0), Points(92.0)) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("a settled card")
}

#[test]
fn the_panel_survives_mask_surrender_and_reversal_until_placement_ends() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let closed = DockGeometry {
        panel: None,
        visibility: Some(Visibility::Rest),
        ..panel
    };
    let (mut mounted, first) = mount_placed(
        "quiet",
        vec![
            (100, Some(panel)),
            (
                150,
                Some(DockGeometry {
                    visibility: None,
                    ..panel
                }),
            ),
            (230, Some(closed)),
            (
                300,
                Some(DockGeometry {
                    panel: Some(12),
                    visibility: None,
                    ..panel
                }),
            ),
            (1000, Some(closed)),
            (1035, None),
        ],
    );
    let card = card_id(&first);
    let mut widths = vec![340.0];
    for _ in 0..57 {
        for item in mounted.step() {
            if let MountItem::Frame { id, frame } = item
                && id == card
            {
                widths.push(frame.size.width.0);
            }
        }
    }
    assert!(
        widths.iter().any(|w| (345.0..510.0).contains(w)),
        "{widths:?}"
    );
    assert!(widths.windows(2).any(|w| w[1] < w[0]), "{widths:?}");
    assert!(
        widths.windows(2).all(|w| (w[1] - w[0]).abs() < 100.0),
        "{widths:?}"
    );
    assert_eq!(widths.last(), Some(&520.0));
    for _ in 0..9 {
        mounted.step();
    }
    assert!(!mounted.core.wants_frame());
}

#[test]
fn the_cloud_is_in_its_header_slot_before_the_tabs_show() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..dock
    };
    WATCH_PANEL.set(true);
    let (mut mounted, first) = mount_placed(
        "quiet",
        vec![(0, Some(dock)), (100, Some(panel)), (400, Some(rest))],
    );
    let mut cloud = CloudFloor::new(&first);
    let [x, y, ..] = dock.local_shape(dock.shapes.panel());
    let header = [x + 40.0, y + 41.0].map(f32::to_bits);
    let mut visible = 0;
    for _ in 0..34 {
        let floor = cloud.update(&mounted.step());
        if PANEL_OPACITY.get() > 0.0 {
            visible += 1;
            assert_eq!(floor.map(|p| p.map(f32::to_bits)), Some(header));
        }
    }
    assert!(visible > 8, "the panel actually showed its tabs");
}

#[test]
fn a_panel_interrupting_the_peek_seats_the_cloud_before_copy_shows() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..dock
    };
    WATCH_PANEL.set(true);
    let (mut mounted, _) = mount_placed(
        "quiet",
        vec![(0, Some(rest)), (100, Some(dock)), (144, Some(panel))],
    );
    let mut cloud = None;
    let [x, y, ..] = dock.local_shape(dock.shapes.panel());
    let header = [x + 40.0, y + 41.0].map(f32::to_bits);
    let mut visible = 0;
    for _ in 0..200 {
        let floor = mounted_floor(&mut cloud, &mounted.step_by(Duration::from_millis(2)));
        if PANEL_OPACITY.get() > 0.0 {
            visible += 1;
            assert_eq!(floor, Some(header));
        }
    }
    assert!(visible > 25, "the interrupted opening showed its copy");
}

#[test]
fn the_direct_open_gives_the_cloud_time_to_travel() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..dock
    };
    let (mut mounted, _) = mount_placed("quiet", vec![(0, Some(rest)), (100, Some(panel))]);
    let [x, y, w, h, _] = dock.local_shape(dock.shapes.pill());
    let pill = [x + w / 2.0, y + h / 2.0].map(f32::to_bits);
    let [x, y, ..] = dock.local_shape(dock.shapes.panel());
    let header = [x + 40.0, y + 41.0].map(f32::to_bits);
    let mut cloud = None;
    let mut departed = None;
    for _ in 0..170 {
        if let Some(floor) = mounted_floor(&mut cloud, &mounted.step_by(Duration::from_millis(2)))
            && floor != pill
        {
            let began = *departed.get_or_insert(mounted.at);
            if floor == header {
                let travelled = mounted.at - began;
                assert!(travelled >= Duration::from_millis(100), "{travelled:?}");
                return;
            }
        }
    }
    panic!("the direct opening never reached the header");
}

#[test]
fn the_closing_cloud_reaches_the_pill_before_unmounting() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..dock
    };
    let (mut mounted, first) = mount_placed("quiet", vec![(0, Some(panel)), (100, Some(rest))]);
    let mut cloud = CloudFloor::new(&first);
    let header = cloud
        .update(&first)
        .expect("the cloud starts in the header");
    let [x, y, w, h, _] = dock.local_shape(dock.shapes.pill());
    let pill = [x + w / 2.0, y + h / 2.0].map(f32::to_bits);
    let mut departed = None;
    let mut travelled = None;
    let mut last = None;
    for _ in 0..200 {
        last = cloud.update(&mounted.step_by(Duration::from_millis(2)));
        if let Some(floor) = last.map(|p| p.map(f32::to_bits))
            && floor != header.map(f32::to_bits)
        {
            let began = *departed.get_or_insert(mounted.at);
            if floor == pill {
                travelled.get_or_insert(mounted.at - began);
            }
        }
    }
    let travelled = travelled.expect("the body reached the pill before it went away");
    assert!(
        travelled >= Duration::from_millis(100),
        "the return lasted only {travelled:?}"
    );
    assert_eq!(last, None, "no body remains on the resting pill");
    assert!(!mounted.core.wants_frame());
    assert_eq!(mounted.core.next_task_timer(), None);
}

#[test]
fn the_return_does_not_resize_a_live_shader_bitmap() {
    let dock = open();
    let panel = DockGeometry {
        panel: Some(11),
        ..dock
    };
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..dock
    };
    let (mut mounted, first) = mount_placed("quiet", vec![(0, Some(panel)), (100, Some(rest))]);
    let (shader, _) = cloud_layer(&first);
    let size = first
        .iter()
        .find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == shader => Some(frame.size),
            _ => None,
        })
        .expect("the mounted shader can draw a bitmap");
    assert!(size.width.0 > 0.0 && size.height.0 > 0.0);
    for _ in 0..200 {
        for item in mounted.step_by(Duration::from_millis(2)) {
            match item {
                MountItem::Frame { id, frame } if id == shader => assert_eq!(frame.size, size),
                MountItem::Delete { id } if id == shader => return,
                _ => {}
            }
        }
    }
    panic!("the shader must unmount at the pill");
}

#[test]
fn a_display_change_lands_on_the_new_panel_and_a_reduced_close_keeps_it_still() {
    let dock = open();
    let other = DockGeometry::new(Position::MiddleRight, [0, 0, 800, 900], 2.0, None)
        .expect("a second display");
    let panel = |d: DockGeometry| DockGeometry {
        panel: Some(7),
        ..d
    };
    let new = panel(other);
    let width = new.local_shape(new.shapes.panel())[2];
    let closed = DockGeometry {
        panel: None,
        visibility: Some(Visibility::Rest),
        ..new
    };
    for preset in ["quiet", "quiet:still"] {
        let (mut mounted, first) = mount_placed(
            preset,
            vec![
                (100, Some(panel(dock))),
                (175, Some(new)),
                (500, Some(closed)),
            ],
        );
        let card = card_id(&first);
        let mut drawn = 340.0;
        for frame in 0..75 {
            for item in mounted.step() {
                if let MountItem::Frame { id, frame } = item
                    && id == card
                {
                    drawn = frame.size.width.0;
                }
            }
            if (13..30).contains(&frame) || (preset == "quiet:still" && (32..36).contains(&frame)) {
                assert_eq!(drawn.to_bits(), width.to_bits(), "{preset} at {frame}");
            }
        }
        assert!(!mounted.core.wants_frame());
    }
}

#[test]
fn an_open_withdrawn_before_its_first_frame_leaves_no_clock_running() {
    let rest = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..open()
    };
    let panel = DockGeometry {
        panel: Some(19),
        ..rest
    };
    let (mut mounted, _) = mount_placed(
        "quiet",
        vec![
            (100, Some(rest)),
            (802, Some(panel)),
            (
                803,
                Some(DockGeometry {
                    panel: None,
                    ..panel
                }),
            ),
        ],
    );
    for _ in 0..51 {
        mounted.step();
    }
    assert!(!mounted.core.wants_frame());
}

#[test]
fn reversing_a_closing_card_keeps_its_position_and_settles_without_a_clock() {
    let (mut peek, first) = mount("quiet", &[1700, 1800]);
    let card = card_id(&first);
    let mut widths = vec![340.0];
    for _ in 0..155 {
        for item in peek.step() {
            if let MountItem::Frame { id, frame } = item
                && id == card
            {
                widths.push(frame.size.width.0);
            }
        }
    }
    let narrowest = widths.iter().copied().fold(340.0, f32::min);
    assert!((64.0..275.0).contains(&narrowest), "{widths:?}");
    assert!(
        widths.windows(2).all(|w| (w[0] - w[1]).abs() < 65.0),
        "{widths:?}"
    );
    assert_eq!(widths.last(), Some(&340.0));
    assert!(!peek.core.wants_frame());
    let next = peek.core.next_task_timer().expect("the trail resumed");
    let items = peek.step_by(next - peek.at);
    assert!(matches!(
        &items[..],
        [MountItem::Shader { layer: Some(_), .. }]
    ));
}

#[test]
fn reduced_motion_fades_the_full_card_for_120_ms_without_moving_it() {
    let (mut peek, first) = mount("quiet:still", &[2000]);
    let card = card_id(&first);
    for _ in 0..121 {
        peek.step();
    }
    let mut opacity = 1.0;
    for step in 1_u8..=7 {
        for item in peek.step() {
            match item {
                MountItem::Frame { id, frame } if id == card => {
                    assert_eq!(frame.size, Size::new(Points(340.0), Points(92.0)));
                }
                MountItem::ViewStyle { id, style } if id == card => opacity = style.opacity,
                _ => {}
            }
        }
        let expected = 1.0 - (FRAME.as_secs_f32() * f32::from(step) / 0.120);
        assert!(
            (opacity - expected).abs() < 0.025,
            "frame {step}: {opacity}"
        );
    }
    peek.step();
    assert!(!peek.core.wants_frame());
    assert_eq!(peek.core.next_task_timer(), None);
}

#[test]
fn live_lines_are_passive_and_retry_is_centered_in_the_proxy_target() {
    let (_, items) = mount("", &[]);
    assert_eq!(texts(&items), ["Retry", "Test failure"]);
    assert!(items.iter().any(|i| matches!(i, MountItem::ViewProps { props, .. }
        if props.accessibility.role == AccessibilityRole::Group && props.accessibility.label.as_deref() == Some("Kumo"))));
    let first = items
        .iter()
        .find_map(|i| match i {
            MountItem::Text { id, text, .. } if &*text.text == "Test failure" => Some(*id),
            _ => None,
        })
        .expect("the state line");
    assert!(
        items
            .iter()
            .any(|i| matches!(i, MountItem::ViewProps { id, props }
        if *id == first && props.accessibility.live_region == LiveRegion::None)),
        "no live region: its change would be read unasked with the task's title"
    );
    assert!(
        items
            .iter()
            .any(|i| matches!(i, MountItem::Frame { frame, .. }
        if frame.origin.x == Points(130.0) && frame.origin.y == Points(50.0)
            && frame.size == Size::new(Points(80.0), Points(24.0))))
    );
}

#[test]
fn the_passive_peek_names_its_keyboard_counterparts() {
    let (_, items) = mount("", &[]);
    let strings = catalog();
    let retry_hint = strings.get(Text::PeekKeyboardRetry);
    for (role, name, hint) in [
        (
            AccessibilityRole::Group,
            "Open Kumochi",
            strings.with_app(Text::PeekKeyboardOpen),
        ),
        (AccessibilityRole::Text, "Retry", retry_hint.clone()),
    ] {
        let (id, props) = items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.role == role
                        && props.accessibility.label.as_deref() == Some(name) =>
                {
                    Some((id, props))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("the HUD should name {name}"));
        let press = items.iter().any(|item| {
            matches!(
                item, MountItem::Events { id: node, events }
                    if node == id && events.contains(nsh_core::EventKind::Press)
            )
        });
        assert!(!press, "a passive node must not report Invoke");
        assert_eq!(props.accessibility.actions.as_slice(), &[]);
        assert!(!props.focus_stop(press));
        assert_eq!(props.accessibility.hint.as_deref(), Some(hint.as_str()));
    }
    let (_, without_offer) = mount("failed", &[]);
    assert!(!without_offer.iter().any(|item| matches!(
        item, MountItem::ViewProps { props, .. }
            if props.accessibility.label.as_deref() == Some("Retry")
                || props.accessibility.hint.as_deref() == Some(retry_hint.as_str())
    )));
}

#[test]
fn the_peek_names_its_stop_and_clear_controls_and_their_keyboard_counterpart() {
    let hint = catalog().get(Text::PeekKeyboardEscape);
    for (escape, label) in [(Escape::Stop, "Stop"), (Escape::Clear, "Clear")] {
        PEEK_COPY.set(Some(PeekCopy::escape_for_tests(escape)));
        let (_, items) = mount("", &[]);
        let line = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if &*text.text == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the peek should show {label}"));
        let props = items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == line => Some(&props.accessibility),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the {label} line should have accessibility properties"));
        assert_eq!(props.role, AccessibilityRole::Text, "{label}");
        assert_eq!(props.label.as_deref(), Some(label), "{label}");
        assert_eq!(props.hint.as_deref(), Some(hint.as_str()), "{label}");
    }
}

#[test]
fn the_offer_lives_only_for_the_committed_retry_row() {
    let (mut peek, _) = mount("", &[100, 700]);
    for publish in peek.core.take_main_thread_tasks() {
        publish.run();
    }
    let first = OFFER.with_borrow(Clone::clone);
    assert_eq!(first.upgrade().as_deref(), Some(&Action::Retry(7)));
    let mut reopened = false;
    for frame in 1..=75 {
        let items = peek.step();
        for publish in peek.core.take_main_thread_tasks() {
            publish.run();
        }
        if frame >= 8 {
            assert!(first.upgrade().is_none(), "the closing row cannot rearm");
            reopened |= texts(&items).contains(&"Retry");
            assert_eq!(
                OFFER.with_borrow(|offer| offer.upgrade().as_deref().copied()),
                reopened.then_some(Action::Retry(7))
            );
        }
    }
    assert!(reopened);
    for _ in 0..25 {
        peek.step();
    }
    assert!(OFFER.with_borrow(|offer| offer.upgrade().is_none()));
}

/// The most a moving step of the core may allocate, frame, tasks and commit together: what it
/// makes at this pin, 61 plus headroom. Each bound uniform is a binding the core resolves again
/// when it changes, so this view binds one.
const BUDGET: u64 = 63;

#[test]
fn the_moving_outline_stays_in_the_same_allocation_budget() {
    STYLES.set(vec![(20, KumoStyle::CottonOutline)]);
    let (mut peek, _) = mount("working", &[]);
    for _ in 0..120 {
        peek.step();
    }
    for step in 0..60 {
        let before = counting::made();
        let items = peek.step();
        let made = counting::made() - before;
        assert!(made <= BUDGET, "step {step} made {made}");
        let [Some(words)] = &layers(&items)[..] else {
            panic!("one changed shader layer");
        };
        assert_eq!(words.len(), 76);
        assert!(f32::from_bits(words[38]) > 0.0, "fleece in motion");
    }
}

#[test]
fn a_moving_step_stays_in_its_allocation_budget_and_a_settled_kumo_allocates_nothing() {
    let (mut peek, _) = mount("working", &[]);
    // Past every first growth.
    for _ in 0..120 {
        peek.step();
    }
    for step in 0..60 {
        let before = counting::made();
        let items = peek.step();
        let made = counting::made() - before;
        assert!(made <= BUDGET, "step {step} made {made}");
        // The step that was counted is one that moved the cloud.
        assert!(matches!(*layers(&items), [Some(_)]), "step {step}");
        assert_eq!(items.len(), 1, "step {step}");
    }
    let panel = DockGeometry {
        panel: Some(1),
        ..open()
    };
    let (mut quiet, _) = mount_placed("quiet", vec![(0, Some(panel))]);
    for _ in 0..120 {
        quiet.step();
    }
    let before = counting::made();
    assert!(quiet.step().is_empty());
    assert_eq!(counting::made() - before, 0);
    assert!(!quiet.core.wants_frame());
    assert_eq!(quiet.core.next_task_timer(), None);
}

#[test]
fn the_open_ground_follows_the_choice_and_the_system_in_place() {
    GROUNDS.set(vec![
        (
            100,
            Choice::Saved(AppearanceSettings {
                look: theme::Look::Day,
                backdrop: Backdrop::Solid,
                kumo_rate: kumochi_protocol::message::KumoRate::Balanced,
                ..AppearanceSettings::default()
            }),
        ),
        (
            200,
            Choice::Saved(AppearanceSettings {
                look: theme::Look::Day,
                backdrop: Backdrop::Blurred,
                kumo_rate: kumochi_protocol::message::KumoRate::Balanced,
                ..AppearanceSettings::default()
            }),
        ),
        (300, Choice::Drawable(Backdrop::Solid)),
        (400, Choice::Drawable(Backdrop::Blurred)),
        (500, Choice::Drawable(Backdrop::Glass)),
        (
            600,
            Choice::Saved(AppearanceSettings {
                look: theme::Look::Day,
                backdrop: Backdrop::Glass,
                kumo_rate: kumochi_protocol::message::KumoRate::Balanced,
                ..AppearanceSettings::default()
            }),
        ),
        (700, Choice::Drawable(Backdrop::Solid)),
        (800, Choice::Drawable(Backdrop::Glass)),
    ]);
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    clock.advance_to(clock.now() + Duration::from_secs(3600));
    let _time = clock.enter();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(theme::tokens().expect("the theme reads"));
    core.mount_root(&Root::new::<Ground>(|| ()));
    let mut items = core.commit().map_or_default(|batch| batch.items);
    let (mut at, start) = (clock.now(), clock.now());
    let mut ground = None;
    let mut seen = Vec::new();
    for checkpoint in [50, 150, 250, 350, 450, 550, 650, 750, 850] {
        while at < start + Duration::from_millis(checkpoint) {
            at += FRAME;
            clock.advance_to(at);
            if core.wants_frame() {
                core.run_frame(at);
            }
            core.run_component_tasks();
            items.extend(core.commit().map_or_default(|batch| batch.items));
        }
        let mut styles = items.iter().filter_map(|item| match item {
            MountItem::ViewStyle { id, style } => Some((*id, style)),
            _ => None,
        });
        // The ground is the one view that ever asks for the blur, so the first one asked for.
        let id = *ground.get_or_insert_with(|| {
            styles
                .clone()
                .find_map(|(id, style)| style.windows_backdrop.map(|_| id))
                .expect("the ground asks for the blur at first")
        });
        let (_, style) = styles
            .rfind(|(node, _)| *node == id)
            .expect("the ground's style");
        seen.push((
            style.background_color.0,
            style.windows_backdrop.is_some(),
            style.macos_backdrop.is_some(),
            style.glass_effect,
        ));
        assert!(
            !items
                .iter()
                .any(|item| matches!(item, MountItem::Remove { id: gone } | MountItem::Delete { id: gone } if *gone == id)),
            "the open ground repaints in place"
        );
    }
    let dusk_blurred = (0x1212_18CC, true, true, GlassEffect::None);
    let day_blurred = (0xFAF9_FFDB, true, true, GlassEffect::None);
    let day_solid = (0xFAF9_FFFF, false, false, GlassEffect::None);
    let day_glass = (0xFAF9_FFCC, false, false, GlassEffect::Regular);
    assert_eq!(
        seen,
        [
            dusk_blurred,
            day_solid,
            day_blurred,
            day_solid,
            day_blurred,
            day_blurred,
            day_glass,
            day_solid,
            day_glass,
        ]
    );
}
