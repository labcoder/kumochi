//! About's Kumo in the Settings content, on a clock that moves a display frame at a time.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::BUILD_ID;
use kumochi_shell_core::presence::geometry::peek::KUMO_UNITS;
use kumochi_shell_core::presence::navigation::Section;
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{Component, Environment, IntoElement, NoEvent, Root, Scope, signal, spawn};
use nsh_core::geometry::{point, px, size};
use nsh_core::platform::{Lifecycle, Os};
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    ApproxTextEngine, Bounds, Command, Core, EventKind, EventPayload, MountItem, NodeId, Points,
    PressEvent, Size,
};

use crate::platform::erase::Screen;
use crate::ui::theme;

use super::{Document, Settings, content, section_refs};

const FRAME: Duration = Duration::from_nanos(16_666_667);

/// What the page is told after it mounts.
#[derive(Clone, Copy)]
enum Change {
    Shown(bool),
    /// Something else on the screen changed.
    Screen,
}

thread_local! {
    static CHANGES: Cell<Option<async_channel::Receiver<Change>>> = const { Cell::new(None) };
}

struct About;

/// The label of the line that opens the licenses.
const LICENSES: &str = "Licenses and notices";

impl Component for About {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let settings = Settings::new(crate::platform::shortcut_section);
        settings.screen.update(|s: &mut Screen| {
            s.about.shipped = [true; Document::ALL.len()];
        });
        let shown = signal(true);
        let changes = CHANGES.take().expect("the test's changes");
        spawn(async move {
            while let Ok(change) = changes.recv().await {
                match change {
                    Change::Shown(is) => shown.set(is),
                    Change::Screen => settings.screen.update(|s: &mut Screen| s.window += 1),
                }
            }
        });
        content(
            settings,
            || Section::About,
            signal(None),
            (px(160.0), section_refs()),
            |_| {},
            |_, _| {},
            |_, _| {},
            (move || shown.get(), |_| {}),
        )
    }
}

struct Page {
    core: Core<ApproxTextEngine>,
    changes: async_channel::Sender<Change>,
    clock: Clock,
    _time: ClockGuard,
    at: Instant,
}

/// The system as a page in a window that is `visible`, or `minimized`, reads it.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "as the platform reports them"
)]
fn system(visible: bool, minimized: bool, reduce_motion: bool) -> Environment {
    let window = size(px(520.0), px(600.0));
    let mut state = WindowState::new(
        Bounds::new(point(px(0.0), px(0.0)), window),
        WindowPlacement::default(),
    );
    (state.visible, state.minimized) = (visible, minimized);
    Environment {
        os: Os::Windows,
        window,
        window_state: Some(state),
        reduce_motion,
        ..Environment::default()
    }
}

impl Page {
    fn open(environment: &Environment) -> (Self, Vec<MountItem>) {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let (changes, told) = async_channel::unbounded();
        CHANGES.set(Some(told));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(520.0), Points(600.0)));
        core.set_tokens(theme::tokens().expect("the theme reads"));
        core.set_environment(*environment);
        core.mount_root(&Root::new::<About>(|| ()));
        let mut page = Self {
            core,
            changes,
            at: clock.now(),
            clock,
            _time: time,
        };
        let items = page.settle();
        (page, items)
    }

    /// What is due commits, with the renderer's first frame for each new shader.
    fn settle(&mut self) -> Vec<MountItem> {
        let mut all = Vec::new();
        loop {
            self.core.run_component_tasks();
            let items = self.core.commit().map_or_default(|batch| batch.items);
            if items.is_empty() {
                return all;
            }
            for item in &items {
                if let MountItem::Shader {
                    id,
                    layer: Some(layer),
                } = item
                    && let Some(payload) = self.core.shader_first_frame(*id, layer.source_revision)
                {
                    self.core.component_event(*id, EventKind::Ready, &payload);
                }
            }
            all.extend(items);
        }
    }

    fn tell(&mut self, change: Change) -> Vec<MountItem> {
        self.changes.try_send(change).expect("the page listens");
        self.settle()
    }

    fn press(&mut self, id: NodeId) -> Vec<MountItem> {
        let press = EventPayload::Press(PressEvent::default());
        assert!(self.core.component_event(id, EventKind::Press, &press));
        self.settle()
    }

    /// Whether each display frame over `time` was asked for, and how far off the floor the Kumo it
    /// drew is, if it drew one unlike the last.
    fn watch(&mut self, time: Duration) -> Vec<(bool, Option<f32>)> {
        let end = self.at + time;
        let mut frames = Vec::new();
        while self.at < end {
            self.at += FRAME;
            self.clock.advance_to(self.at);
            let asked = self.core.wants_frame();
            if asked {
                self.core.run_frame(self.at);
            }
            frames.push((asked, lift(&self.settle())));
        }
        frames
    }

    /// Whether About asks for neither a frame nor a timer.
    fn sleeps(&self) -> bool {
        !self.core.wants_frame() && self.core.next_task_timer().is_none()
    }
}

/// How often `items` give a shader something to draw.
fn drawn(items: &[MountItem]) -> usize {
    let draws = |item: &&MountItem| matches!(item, MountItem::Shader { layer: Some(_), .. });
    items.iter().filter(draws).count()
}

/// How far off the floor the Kumo last drawn in `items` is, in body units.
fn lift(items: &[MountItem]) -> Option<f32> {
    items.iter().rev().find_map(|item| match item {
        MountItem::Shader {
            layer: Some(layer), ..
        } => Some(f32::from_bits(layer.uniforms[2])),
        _ => None,
    })
}

const LIVE: fn() -> Environment = || system(true, false, false);

/// About's Kumo is the shaded one, larger than on the peek, who rests between happy moves and
/// keeps making them.
#[test]
fn about_s_kumo_keeps_making_happy_moves() {
    let (mut page, items) = Page::open(&LIVE());
    let (kumo, [x, floor, unit]) = items
        .iter()
        .find_map(|item| match item {
            MountItem::Shader {
                id,
                layer: Some(layer),
            } => {
                let word = |at: usize| f32::from_bits(layer.uniforms[at]);
                Some((*id, [32, 33, 34].map(word)))
            }
            _ => None,
        })
        .expect("About draws the shaded Kumo");
    assert!(unit > 64.0 / KUMO_UNITS, "larger than on the peek");
    let frame = page.core.measure(kumo).expect("laid out").frame;
    let below = frame.size.height.0 - floor;
    // The light fades out within 2.1 units to a side, 2.4 up and 1.1 down.
    let room = [x, frame.size.width.0 - x, floor, below].map(|side| side / unit);
    for (room, light) in room.into_iter().zip([2.1, 2.1, 2.4, 1.1]) {
        assert!(room > light - 0.001, "the light has {room} of {light}");
    }
    let frames = page.watch(Duration::from_secs(30));
    // The third round's first hops are under way at 27 seconds: two, one, two, one, two.
    let lifts: Vec<_> = frames.iter().filter_map(|(_, lift)| *lift).collect();
    let tops = lifts.windows(3).filter(|w| w[0] < w[1] && w[1] >= w[2]);
    // At rest he hangs 0.05 off the floor.
    let hops: Vec<_> = tops.map(|w| w[1]).filter(|top| *top > 0.07).collect();
    assert_eq!(hops.len(), 8, "{hops:?}");
    let rests = frames.iter().filter(|(asked, _)| !asked).count();
    assert!(rests * 3 > frames.len(), "he rests between moves: {rests}");
    assert_eq!(page.core.measure(kumo).expect("mounted").frame, frame);
}

/// Something else on the screen changing leaves Kumo mounted, mid-move or not.
#[test]
fn a_screen_update_leaves_about_s_kumo_mounted() {
    let (mut page, items) = Page::open(&LIVE());
    assert_eq!(drawn(&items), 1);
    assert_eq!(drawn(&page.tell(Change::Screen)), 0);
}

/// Under reduced motion he smiles and holds still: no frame, and no timer to wake for.
#[test]
fn about_s_kumo_is_still_under_reduced_motion() {
    let (mut page, items) = Page::open(&system(true, false, true));
    assert_eq!(drawn(&items), 1, "he is drawn once");
    page.watch(Duration::from_secs(1));
    assert!(page.sleeps());
    let frames = page.watch(Duration::from_secs(20));
    assert!(frames.iter().all(|frame| *frame == (false, None)));
}

/// Another app in front leaves him mounted and moving.
#[test]
fn about_s_kumo_keeps_moving_beside_the_app_in_use() {
    let (mut page, _) = Page::open(&LIVE());
    page.core.set_environment(Environment {
        lifecycle: Lifecycle::Inactive,
        ..LIVE()
    });
    assert_eq!(drawn(&page.settle()), 0);
    let frames = page.watch(Duration::from_secs(10));
    assert!(frames.iter().any(|(asked, _)| *asked));
}

/// Without a shader he is the plain face, with no timer left to wake for.
#[test]
fn about_s_kumo_waits_for_nothing_without_a_shader() {
    let (mut page, _) = Page::open(&LIVE());
    page.core.set_environment(Environment {
        shaders: false,
        ..LIVE()
    });
    page.settle();
    page.watch(Duration::from_secs(1));
    assert!(page.sleeps());
}

/// While About isn't shown, its window is hidden or minimized, or the display is off, there are no
/// frames and no timers, mid-move too; he is back when it shows again.
#[test]
fn about_s_kumo_takes_no_frames_out_of_sight() {
    type Set = fn(&mut Page, bool) -> Vec<MountItem>;
    let cases: [(&str, Set); 4] = [
        ("another tab", |page, shown| page.tell(Change::Shown(shown))),
        ("a hidden window", |page, shown| {
            page.core.set_environment(system(shown, false, false));
            page.settle()
        }),
        ("a minimized window", |page, shown| {
            page.core.set_environment(system(true, !shown, false));
            page.settle()
        }),
        // Windows still calls the window visible then.
        ("a display that is off", |page, shown| {
            page.core.set_environment(Environment {
                lifecycle: if shown {
                    Lifecycle::Active
                } else {
                    Lifecycle::Background
                },
                ..LIVE()
            });
            page.settle()
        }),
    ];
    for (name, set) in cases {
        let (mut page, _) = Page::open(&LIVE());
        let start = page.at;
        while !page.core.wants_frame() && page.at < start + Duration::from_secs(20) {
            page.watch(FRAME);
        }
        set(&mut page, false);
        assert!(page.sleeps(), "{name}");
        let frames = page.watch(Duration::from_secs(20));
        assert!(frames.iter().all(|f| *f == (false, None)), "{name}");
        assert_eq!(drawn(&set(&mut page, true)), 1, "{name} shows him again");
        let frames = page.watch(Duration::from_secs(10));
        assert!(frames.iter().any(|(asked, _)| *asked), "{name} moves again");
    }
}

/// The control screen readers hear as `name`, as last drawn in `items`.
fn named(items: &[MountItem], name: &str) -> Option<NodeId> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(name) =>
        {
            Some(*id)
        }
        // A label that changes later arrives on its own.
        MountItem::AccessibilityLabel { id, label } if label.as_deref() == Some(name) => Some(*id),
        _ => None,
    })
}

/// About shows the build id both halves share, and its button copies all of it.
#[test]
fn the_build_is_shown_and_copied_whole() {
    let (mut page, items) = Page::open(&LIVE());
    let clipboard = Arc::new(MemoryClipboard::new(None));
    page.core
        .set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
    assert!(
        items.iter().any(|item| matches!(
            item,
            MountItem::Text { text, .. } if text.text.replace('\u{200B}', "") == BUILD_ID
        )),
        "shown"
    );
    assert!(named(&items, BUILD_ID).is_some(), "read without its breaks");
    let button = named(&items, "Copy version and build").expect("named for screen readers");
    let mut items = page.press(button);
    // The clipboard answers after the press's own commit.
    items.extend(page.settle());
    assert_eq!(clipboard.text().as_deref(), Some(BUILD_ID));
    assert_eq!(named(&items, "Copied"), Some(button), "and says so");
}

/// The line that opens the licenses, as last drawn in `items`, and whether it says they're open.
fn licenses(items: &[MountItem]) -> Option<(NodeId, bool)> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(LICENSES) =>
        {
            Some((*id, props.accessibility.state.expanded == Some(true)))
        }
        _ => None,
    })
}

/// Licenses left open are closed on the next visit to Settings, and opening them leaves Kumo as he
/// was.
#[test]
fn the_licenses_are_closed_on_each_visit() {
    let (mut page, items) = Page::open(&LIVE());
    let (line, open) = licenses(&items).expect("the line shows");
    assert!(!open);
    let items = page.press(line);
    assert_eq!(licenses(&items), Some((line, true)));
    assert_eq!(drawn(&items), 0);

    page.tell(Change::Shown(false));
    let (_, open) = licenses(&page.tell(Change::Shown(true))).expect("the line is back");
    assert!(!open);
}

/// Opened licenses that would be below what shows of the page scroll into view. Where they fit,
/// and as they close, the page stays where it is.
#[test]
fn opening_the_licenses_scrolls_only_where_they_do_not_fit() {
    for (scale, scrolls) in [(1.0, false), (2.25, true)] {
        let (mut page, mut items) = Page::open(&LIVE());
        page.core.set_font_scale(scale);
        items.extend(page.settle());
        let (line, _) = licenses(&items).expect("the line shows");
        for moves in [scrolls, false] {
            let moved = page.press(line).iter().any(|item| {
                matches!(
                    item,
                    MountItem::Command {
                        command: Command::ScrollTo { .. },
                        ..
                    }
                )
            });
            assert_eq!(moved, moves, "{scale}×");
        }
    }
}
