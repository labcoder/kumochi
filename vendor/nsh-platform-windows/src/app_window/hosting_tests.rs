// Modified for Kumochi: shader views on visuals (docs/development/shell-nsh.md).
//! A fill shader in a see-through window of the app's own: hosted on a
//! visual of its own once it settles, drawn again when it moves, and shown
//! by every window frame in between (`crate::shader::host`).

use std::sync::Arc;

use nsh_core::{
    Bounds, Command, MountItem, Point, ROOT_ID, Size, ViewKind,
    desktop::{WindowAttributes, WindowKind, WindowOptions},
    shader::{Shader, ShaderLayer},
};

use super::*;
use crate::shader::host::{
    SETTLED, bitmaps_for_test, host_for_test, presented_for_test, promoting_for_test,
    serial_for_test, unpresented_promote_for_test, visual_shown_for_test,
};
#[cfg(feature = "test-support")]
use crate::shader::host::{fail_visual_waits_for_test, pending_for_test};

const WINDOW: NodeId = 96;
const FILL: NodeId = 100;
const CARD: NodeId = 101;

/// A shown 200×140 see-through window with a fill shader (`FILL`) and a
/// card (`CARD`) painted after it, over part of it.
struct Hosting {
    app: Rc<crate::app::AppView>,
    window: Rc<AppWindow>,
    fill: NshView,
}

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
    Bounds::new(
        Point::new(Points(x), Points(y)),
        Size::new(Points(w), Points(h)),
    )
}

impl Hosting {
    /// `None` without a device to draw or render with; `shader` is the
    /// fill's WGSL.
    fn new(shader: &str) -> Option<Hosting> {
        crate::gfx::get().ok()?;
        Self::on(
            crate::app::AppView::new(None, Default::default()).unwrap(),
            shader,
        )
    }

    /// As [`Hosting::new`], in `app`.
    fn on(app: Rc<crate::app::AppView>, shader: &str) -> Option<Hosting> {
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

        let surface = app.surface().clone();
        let mut open = OpenWindow::default();
        open.options = WindowOptions::new("hosting");
        open.options.kind = WindowKind::Normal;
        open.options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
        open.options.attributes.transparent = Some(true);
        let layer = Arc::new(ShaderLayer::new(
            Shader::compile(shader).expect("a valid shader"),
            &[],
            &mut Vec::new(),
        ));
        {
            let mut m = surface.mounter.borrow_mut();
            for item in [
                MountItem::Create {
                    id: WINDOW,
                    kind: ViewKind::Modal,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: WINDOW,
                    before: None,
                },
                MountItem::Command {
                    id: WINDOW,
                    command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
                },
                MountItem::Create {
                    id: FILL,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: WINDOW,
                    child: FILL,
                    before: None,
                },
                MountItem::Shader {
                    id: FILL,
                    layer: Some(layer),
                },
                MountItem::Create {
                    id: CARD,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: WINDOW,
                    child: CARD,
                    before: None,
                },
            ] {
                m.apply(&surface, &item);
            }
            m.end_batch(&surface);
        }
        let window = get(&surface, WINDOW).expect("the window");
        assert!(
            window.composition.is_some(),
            "a see-through window composes"
        );
        window.show_state.set(ShowState::Opened);
        window.positioned.set(true);
        window.pixels.set((200, 140));
        window.view.state_mut().frame = bounds(0.0, 0.0, 200.0, 140.0);
        let fill = surface.view(FILL).expect("the fill");
        fill.state_mut().frame = bounds(20.0, 20.0, 80.0, 60.0);
        crate::shader::resized(&fill);
        let card = surface.view(CARD).expect("the card");
        card.state_mut().frame = bounds(60.0, 60.0, 100.0, 50.0);
        card.state_mut().style.background_color = Color(0x2244_88ff);
        // SAFETY: shows the test window without stealing focus.
        let _ = unsafe { ShowWindow(window.hwnd, SW_SHOWNOACTIVATE) };
        if !surface.wait_for_shader_renderer() {
            return None;
        }
        Some(Hosting { app, window, fill })
    }

    fn surface(&self) -> &Rc<Surface> {
        self.app.surface()
    }

    fn host(&self) -> &'static str {
        host_for_test(&self.fill).0
    }

    /// Whether the window's last frame placed the fill's visual.
    fn composed(&self) -> bool {
        let Some(item) = host_for_test(&self.fill).1 else {
            return false;
        };
        self.window
            .composed
            .borrow()
            .iter()
            .any(|c| Rc::ptr_eq(c, &item))
    }

    /// Draws the window once its last frame is shown; whether the frame
    /// showed the fill: drew it, or composed a visual showing it.
    fn paint(&self) -> bool {
        if let Some(chain) = self.window.swap.borrow().as_ref() {
            let _ = chain.wait_ready();
        }
        let drawn = bitmaps_for_test();
        paint(self.surface(), &self.window);
        bitmaps_for_test() > drawn || (self.composed() && visual_shown_for_test(&self.fill))
    }

    /// One frame of the fill's ticker, after a while for the GPU.
    fn tick(&self) {
        std::thread::sleep(std::time::Duration::from_millis(4));
        let _ = crate::shader::frame_for_test(self.surface(), &self.fill);
    }

    /// Ticks the fill and draws the window for `time`.
    fn frames_for(&self, time: std::time::Duration) {
        let start = std::time::Instant::now();
        while start.elapsed() < time {
            self.tick();
            self.window.damage.whole();
            self.paint();
        }
    }

    /// Draws the window while it asks (before the fill's next frame) and
    /// ticks, until `host` is reached or 400 rounds passed: whether every
    /// frame drawn meanwhile showed the fill once one had, and how many
    /// were drawn while it was promoting.
    fn run_until(&self, host: &str) -> (bool, u32) {
        let mut shown = false;
        let mut always = true;
        let mut promoting = 0;
        for _ in 0..400 {
            for _ in 0..3 {
                if !self.window.invalid.get() {
                    break;
                }
                promoting += u32::from(self.host() == "promoting");
                let showed = self.paint();
                always &= showed || !shown;
                shown |= showed;
            }
            if self.host() == host {
                break;
            }
            self.tick();
        }
        (always, promoting)
    }
}

impl Drop for Hosting {
    fn drop(&mut self) {
        // The textures it opened on the window's device go while the
        // device does.
        drop(self.fill.state_mut().shader.take());
        close_all(self.app.surface());
        // SAFETY: destroying the test app host window.
        let _ = unsafe { DestroyWindow(self.app.hwnd()) };
    }
}

const MOVING: &str =
    "fn shade(uv: vec2f) -> vec4f {\n    return vec4f(uv, sin(nsh.time) * 0.5 + 0.5, 1.0);\n}\n";

/// Once the fill has stayed put for a while, the window composes its
/// visual (below the card's layer) and stops drawing it, and its frames ask
/// for no window frame; every window frame shows it on the way there.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_settled_fill_is_composed_and_its_frames_ask_for_no_window_frame -- --ignored"]
fn a_settled_fill_is_composed_and_its_frames_ask_for_no_window_frame() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let (shown, promoting) = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    assert!(promoting > 0, "a window frame was drawn while promoting");
    assert!(shown, "every window frame showed the fill");
    w.paint();
    assert!(w.composed(), "the window composes its visual");
    assert_eq!(
        w.window
            .composition
            .as_ref()
            .and_then(|c| c.layer_state_for_test(0))
            .map(|(target, _)| target),
        Some(true),
        "the card is drawn into a layer above the visual"
    );
    let serial = serial_for_test(&w.fill);
    w.window.invalid.set(false);
    for _ in 0..20 {
        w.tick();
    }
    assert_ne!(
        serial_for_test(&w.fill),
        serial,
        "the visual was presented new frames"
    );
    assert!(!w.window.invalid.get(), "no window frame was asked for");
    // Back to back, faster than the display: frames whose swap chain still
    // holds the last one are skipped rather than waited for.
    let serial = serial_for_test(&w.fill);
    for _ in 0..10 {
        let _ = crate::shader::frame_for_test(w.surface(), &w.fill);
    }
    assert!(
        serial_for_test(&w.fill) < serial + 10,
        "a frame on its way skips the next"
    );
}

/// A promoted fill's frames go to its visual only once a window frame that
/// still drew it placed the visual: frames it renders before that stay
/// drawn by the window.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_promoted_fill_is_drawn_until_its_window_places_its_visual -- --ignored"]
fn a_promoted_fill_is_drawn_until_its_window_places_its_visual() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    for _ in 0..400 {
        if w.window.invalid.get() {
            w.paint();
        }
        if w.host() == "promoting" {
            break;
        }
        w.tick();
    }
    assert_eq!(w.host(), "promoting");
    assert!(!w.composed(), "no window frame placed the visual yet");
    for _ in 0..5 {
        w.tick();
    }
    assert!(
        !visual_shown_for_test(&w.fill),
        "unplaced, the visual gets no frame"
    );
    assert_eq!(w.host(), "promoting");
    let drawn = bitmaps_for_test();
    w.paint();
    assert_eq!(bitmaps_for_test(), drawn + 1, "the placing frame draws it");
    assert!(w.composed(), "and places the visual");
    w.tick();
    assert_eq!(w.host(), "hosted");
}

/// A promoting fill whose visual already shows its frames (the ticker names
/// it hosted only at its next frame) has no shared frame left: the window
/// composes it without looking for one, so it stays hosted, and a move
/// leaves with the visual kept where the fill now is.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_promoting_fill_its_visual_shows_is_composed_not_drawn -- --ignored"]
fn a_promoting_fill_its_visual_shows_is_composed_not_drawn() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    promoting_for_test(&w.fill);
    let drawn = bitmaps_for_test();
    for _ in 0..2 {
        w.window.damage.whole();
        assert!(w.paint(), "the frame shows it");
        assert_eq!(bitmaps_for_test(), drawn, "nothing left to draw");
        assert!(w.composed(), "its visual is composed");
        assert_ne!(w.host(), "drawn", "it stays on its visual");
    }
    promoting_for_test(&w.fill);
    w.fill.state_mut().frame = bounds(30.0, 20.0, 80.0, 60.0);
    w.window.damage.whole();
    assert!(w.paint(), "the frame that found it moved shows it");
    assert_eq!(w.host(), "leaving");
}

/// Hiding the window ends its fill's hosting: drawn again, and its visual
/// lets go of the frames.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_hidden_window_ends_its_fills_hosting -- --ignored"]
fn a_hidden_window_ends_its_fills_hosting() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    release_surface(&w.window);
    assert_eq!(w.host(), "drawn");
    assert!(!visual_shown_for_test(&w.fill), "no visual shows it");
}

/// A window hidden while its fill is hosted draws the fill in its first
/// frame once shown again, before the fill's ticker renders another.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_window_shown_again_draws_its_fill_in_its_first_frame -- --ignored"]
fn a_window_shown_again_draws_its_fill_in_its_first_frame() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    release_surface(&w.window);
    assert_eq!(w.host(), "drawn");
    // The GPU finishes what was rendered as it hid.
    std::thread::sleep(std::time::Duration::from_millis(50));
    w.surface().visibility_changed();
    w.window.damage.whole();
    let drawn = bitmaps_for_test();
    w.paint();
    assert_eq!(
        bitmaps_for_test(),
        drawn + 1,
        "its first frame draws the fill"
    );
}

/// The frame a fill collects as it comes back into sight redraws its view:
/// a window that kept its swap chain while out of sight paints nothing else.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_fill_back_in_sight_redraws_with_the_frame_it_collects -- --ignored"]
fn a_fill_back_in_sight_redraws_with_the_frame_it_collects() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    release_surface(&w.window);
    assert_eq!(w.host(), "drawn");
    // The GPU finishes what was rendered as it hid.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let before = w.fill.content_changes();
    crate::shader::reveal();
    assert!(
        w.fill.content_changes() > before,
        "the collected frame redraws its view"
    );
}

/// A hosted fill its window no longer draws (out of the frame) leaves the
/// composition and is drawn when it comes back.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_hosted_fill_the_window_stops_drawing_is_dropped -- --ignored"]
fn a_hosted_fill_the_window_stops_drawing_is_dropped() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    w.fill.state_mut().frame = bounds(20.0, 20.0, 0.0, 60.0);
    w.window.damage.whole();
    w.paint();
    assert_eq!(w.host(), "drawn");
    assert!(!w.composed(), "its visual is out of the tree");
}

/// A visual whose swap chain keeps failing (every wait on it fails, as a
/// lost one's does) is given three frames in a row, and then the fill is
/// drawn again.
#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_visual_failing_three_frames_in_a_row_is_dropped -- --ignored"]
fn a_visual_failing_three_frames_in_a_row_is_dropped() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    fail_visual_waits_for_test(&w.fill);
    for failed in 1..3 {
        w.tick();
        assert_eq!(w.host(), "hosted", "{failed} failed frames in a row");
    }
    w.tick();
    assert_eq!(w.host(), "drawn", "three failed frames in a row");
    assert!(!visual_shown_for_test(&w.fill), "its visual lets go");
}

/// What a window pass asked is forgotten when its frame is never presented:
/// a fill such a pass asked to promote, which may no longer be hosted by
/// the next frame (it got a border), stays drawn.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_window_frame_never_presented_asks_nothing -- --ignored"]
fn a_window_frame_never_presented_asks_nothing() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    unpresented_promote_for_test(&w.fill);
    {
        let mut s = w.fill.state_mut();
        s.style.borders.widths = nsh_core::geometry::Edges::all(Points(2.0));
        s.style.borders.colors = [Color(0xff00_00ff); 4];
    }
    w.window.damage.whole();
    let presented = presented_for_test();
    w.paint();
    assert_eq!(
        presented_for_test(),
        presented + 1,
        "the next frame was presented"
    );
    assert_eq!(w.host(), "drawn");
}

/// A fill that moves is drawn again by its window, and every window frame
/// shows it while it leaves its visual.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_moved_fill_is_drawn_again_and_shown_on_the_way -- --ignored"]
fn a_moved_fill_is_drawn_again_and_shown_on_the_way() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    w.fill.state_mut().frame = bounds(30.0, 20.0, 80.0, 60.0);
    w.window.damage.whole();
    assert!(w.paint(), "the frame that found it moved shows it");
    assert_eq!(w.host(), "leaving");
    let (always, _) = w.run_until("drawn");
    assert_eq!(w.host(), "drawn");
    assert!(always, "every window frame showed the fill");
    w.window.damage.whole();
    assert!(w.paint());
    assert!(!w.composed(), "its visual is out of the tree");
}

/// A hosted fill the window comes to draw only in a pass drawn offscreen
/// (`make` gives it a filter or a perspective, which a visual takes
/// neither of) leaves its visual, which stays where the window placed it
/// until a frame of the fill can be drawn there; drawn that way, it is never
/// hosted again. A hosted fill's window is not motion-cached meanwhile.
fn drawn_offscreen(make: fn(&Hosting)) -> Hosting {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    assert!(
        !crate::render::cacheable_for_test(&w.window.view),
        "its window is not motion-cached"
    );
    make(&w);
    w.window.damage.whole();
    assert!(w.paint(), "the frame that draws it offscreen shows it");
    assert_eq!(w.host(), "leaving");
    let (always, _) = w.run_until("drawn");
    assert_eq!(w.host(), "drawn");
    assert!(always, "every window frame showed the fill");
    let start = std::time::Instant::now();
    while start.elapsed() < SETTLED * 2 {
        w.tick();
        w.window.damage.whole();
        assert!(w.paint(), "drawn offscreen");
    }
    assert_eq!(w.host(), "drawn");
    w
}

#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_hosted_fill_drawn_through_a_filter_keeps_its_visual_until_it_is_drawn -- --ignored"]
fn a_hosted_fill_drawn_through_a_filter_keeps_its_visual_until_it_is_drawn() {
    let w = drawn_offscreen(|w| {
        w.fill.state_mut().style.effects = Some(Arc::new(nsh_core::Effects {
            filters: vec![nsh_core::Filter::Blur(Points(2.0))],
            ..Default::default()
        }));
    });
    assert!(
        crate::render::cacheable_for_test(&w.window.view),
        "drawn, its window may be cached again"
    );
}

#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_hosted_fill_drawn_through_a_perspective_keeps_its_visual_until_it_is_drawn -- --ignored"]
fn a_hosted_fill_drawn_through_a_perspective_keeps_its_visual_until_it_is_drawn() {
    drawn_offscreen(|w| {
        let mut s = w.fill.state_mut();
        s.style
            .transform
            .push(nsh_core::TransformKind::Perspective, 600.0);
        s.style
            .transform
            .push(nsh_core::TransformKind::RotateY, 20.0);
    });
}

/// A fill whose frames do not change (it reads no clock) renders once and
/// is never hosted, however many window frames it stays put for.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_fill_that_renders_once_is_never_hosted -- --ignored"]
fn a_fill_that_renders_once_is_never_hosted() {
    let still = "fn shade(uv: vec2f) -> vec4f {\n    return vec4f(uv, 0.0, 1.0);\n}\n";
    let w = Hosting::new(still).expect("a GPU and its shader device");
    w.frames_for(SETTLED * 2);
    assert_eq!(w.host(), "drawn");
}

/// A fill that pauses for less than [`SETTLED`] at a time is drawn all the
/// way: no visual is made for it, to be dropped at its next move.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_fill_that_only_pauses_is_never_hosted -- --ignored"]
fn a_fill_that_only_pauses_is_never_hosted() {
    let w = Hosting::new(MOVING).expect("a GPU and its shader device");
    for x in [20.0, 21.0, 22.0, 23.0] {
        w.fill.state_mut().frame = bounds(x, 20.0, 80.0, 60.0);
        w.frames_for(SETTLED * 3 / 5);
        assert_eq!(w.host(), "drawn", "at {x}");
    }
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted", "once it stays");
}

/// What keeps a settled fill drawn, one case each: its frames' pixels are
/// not the window's (another scale), it has a child, a border, an outline,
/// a turn, a clipping ancestor with rounded corners, a view reads what is
/// behind it.
#[test]
#[ignore = "requires a GPU and its shader device; run cargo test -p nsh-platform-windows --lib a_fill_the_window_cannot_compose_stays_drawn -- --ignored"]
fn a_fill_the_window_cannot_compose_stays_drawn() {
    /// Makes the case; what it returns lives as long as the window.
    type Case = fn(&Hosting) -> Option<NshView>;
    let cases: [(&str, Case); 7] = [
        ("another scale", |w| {
            w.window.scale.set(1.5);
            None
        }),
        ("a child", |w| {
            let child = NshView::new(110, ViewKind::View);
            child.insert_before(&w.fill, None);
            child.state_mut().frame = bounds(0.0, 0.0, 10.0, 10.0);
            Some(child)
        }),
        ("a border", |w| {
            let mut s = w.fill.state_mut();
            s.style.borders.widths = nsh_core::geometry::Edges::all(Points(2.0));
            s.style.borders.colors = [Color(0xff00_00ff); 4];
            None
        }),
        ("an outline", |w| {
            let mut s = w.fill.state_mut();
            s.style.outline.width = Points(2.0);
            s.style.outline.color = Color(0xff00_00ff);
            None
        }),
        ("a turn", |w| {
            w.fill
                .state_mut()
                .style
                .transform
                .push(nsh_core::TransformKind::Rotate, 30.0);
            None
        }),
        ("a rounded clip", |w| {
            let mut s = w.window.view.state_mut();
            s.style.overflow_hidden = true;
            s.style.border_radius = Points(12.0);
            None
        }),
        ("a backdrop reader", |w| {
            let reader = NshView::new(111, ViewKind::View);
            w.surface()
                .backdrop_readers
                .borrow_mut()
                .push(reader.downgrade());
            Some(reader)
        }),
    ];
    for (case, make) in cases {
        let w = Hosting::new(MOVING).expect("a GPU and its shader device");
        let _kept = make(&w);
        w.frames_for(SETTLED * 2);
        assert_eq!(w.host(), "drawn", "{case}");
    }
}

/// Whether this is the test's own process; otherwise runs `name` alone in
/// one and asserts it passed. A process has one DX12 replacement, and its
/// hardware device is the one every test in it would share.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
fn alone(name: &str) -> bool {
    let args = ["--ignored", "--exact", name];
    if std::env::args().skip(1).eq(args.iter().copied()) {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args(args)
        .status()
        .expect("the test's own process");
    assert!(status.success(), "alone: {status}");
    false
}

/// A Rust root that sends nothing after its first frame: the engine a
/// replacement device's fallback goes through.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
#[nsh_core::prelude::component]
fn Still() -> impl nsh_core::prelude::IntoElement {
    nsh_core::prelude::view()
}

/// A driver reset while a fill is hosted: its window takes it back and its
/// visual lets go of the removed device's frames; on the replacement device
/// it settles onto a visual again, which is presented new frames. Its device
/// is one apart from the process's own, as nsh-engine's removal tests do.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
#[test]
#[ignore = "requires a GPU supporting independent DX12 devices and a process of its own; run cargo test -p nsh-platform-windows --lib a_removed_device_ends_hosting_and_its_replacement_hosts_again -- --ignored"]
fn a_removed_device_ends_hosting_and_its_replacement_hosts_again() {
    if !alone(
        "app_window::hosting_tests::a_removed_device_ends_hosting_and_its_replacement_hosts_again",
    ) {
        return;
    }
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    // Before the window: starting an engine closes the surface's windows.
    app.surface()
        .start(nsh_engine::EngineConfig::new(nsh_engine::App::Rust(
            nsh_core::element::Root::new::<Still>(|| ()),
        )));
    let surface = app.surface().clone();
    assert!(surface.wait_for_shader_renderer(), "a shader device");
    // The fill renders on a device apart from the process's own, which a
    // removal would leave nothing to be replaced beside.
    let apart = surface
        .shader_renderer()
        .and_then(|d| d.independent_for_test())
        .expect("a device apart");
    surface.set_shader_renderer_for_test(apart);
    let w = Hosting::on(app, MOVING).expect("a shader device");
    w.surface().drain();
    removed_and_replaced(&w, true);
    w.surface().stop();
}

/// The same with the process's own hardware device removed, as a driver
/// reset removes it: the replacement opens once every view let go of it.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
#[test]
#[ignore = "requires a GPU and a process of its own; run cargo test -p nsh-platform-windows --lib a_removed_own_device_is_released_and_replaced -- --ignored"]
fn a_removed_own_device_is_released_and_replaced() {
    if !alone("app_window::hosting_tests::a_removed_own_device_is_released_and_replaced") {
        return;
    }
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    app.surface()
        .start(nsh_engine::EngineConfig::new(nsh_engine::App::Rust(
            nsh_core::element::Root::new::<Still>(|| ()),
        )));
    let w = Hosting::on(app, MOVING).expect("a shader device");
    w.surface().drain();
    removed_and_replaced(&w, true);
    w.surface().stop();
}

/// The same with the fill drawn by its window from shared textures when the
/// device goes: the textures a frame went to keep the removed device until
/// the device's replacement opens, which releases them.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
#[test]
#[ignore = "requires a GPU and a process of its own; run cargo test -p nsh-platform-windows --lib a_removed_drawn_device_is_released_and_replaced -- --ignored"]
fn a_removed_drawn_device_is_released_and_replaced() {
    if !alone("app_window::hosting_tests::a_removed_drawn_device_is_released_and_replaced") {
        return;
    }
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    app.surface()
        .start(nsh_engine::EngineConfig::new(nsh_engine::App::Rust(
            nsh_core::element::Root::new::<Still>(|| ()),
        )));
    let w = Hosting::on(app, MOVING).expect("a shader device");
    w.surface().drain();
    removed_and_replaced(&w, false);
    w.surface().stop();
}

/// Ticks and draws until `w`'s window drew its fill.
#[cfg(feature = "test-support")]
fn drawn_once(w: &Hosting) {
    let drawn = bitmaps_for_test();
    for _ in 0..400 {
        if w.window.invalid.get() {
            w.paint();
        }
        if bitmaps_for_test() > drawn {
            break;
        }
        w.tick();
    }
    assert!(bitmaps_for_test() > drawn, "its window drew it");
    assert_eq!(w.host(), "drawn");
}

/// What an app shows with shaders to be had, and without.
#[cfg(feature = "test-support")]
#[nsh_core::prelude::component]
fn Pictured() -> impl nsh_core::prelude::IntoElement {
    use nsh_core::prelude::*;
    view().child(
        when(shaders_available, || view().test_id("ink")).otherwise(|| view().test_id("plain")),
    )
}

/// A device no Direct3D 12 watcher follows is lost while a view shows its
/// frames and waits for one more, whose buffer goes with the device: the view
/// leaves it unread and lets go of the device, and the app shows its plain
/// picture.
#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires a Vulkan driver; run cargo test -p nsh-platform-windows --lib a_lost_vulkan_device_leaves_the_app_its_plain_picture -- --ignored"]
fn a_lost_vulkan_device_leaves_the_app_its_plain_picture() {
    fn has(view: &NshView, name: &str) -> bool {
        view.state().props.test_id.as_deref() == Some(name)
            || view.with_children(|children| children.iter().any(|v| has(v, name)))
    }
    let app = crate::app::AppView::new(None, Default::default()).unwrap();
    app.surface()
        .start(nsh_engine::EngineConfig::new(nsh_engine::App::Rust(
            nsh_core::element::Root::new::<Pictured>(|| ()),
        )));
    let device =
        nsh_engine::shader::Renderer::vulkan_for_test(nsh_engine::shader::PixelFormat::Bgra)
            .expect("a Vulkan device");
    app.surface().set_shader_renderer_for_test(device);
    let w = Hosting::on(app, MOVING).expect("a shader device");
    let shows = |name| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !has(&w.surface().root, name) {
            assert!(std::time::Instant::now() < end, "{name} never showed");
            w.tick();
            w.surface().drain();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    shows("ink");
    drawn_once(&w);
    let device = w.surface().shader_renderer().expect("the device");
    for _ in 0..400 {
        if pending_for_test(&w.fill) {
            break;
        }
        w.tick();
    }
    // Only a tick polls, so the next one hears of the frame and the loss at once.
    assert!(pending_for_test(&w.fill), "a frame is on its way back");
    device.destroy_for_test();
    let lost = Rc::downgrade(&device);
    drop(device);
    shows("plain");
    assert!(!has(&w.surface().root, "ink"));
    assert!(w.surface().shader_renderer().is_none());
    assert!(lost.upgrade().is_none(), "nothing holds the lost device");
    w.surface().stop();
}

/// Hosts `w`'s fill (or has its window draw it once, unhosted), removes its
/// device, and checks the fill is drawn, then hosted again on a replacement
/// that renders.
#[cfg(all(feature = "dx12-shader-recovery", feature = "test-support"))]
fn removed_and_replaced(w: &Hosting, hosted: bool) {
    if hosted {
        let _ = w.run_until("hosted");
        assert_eq!(w.host(), "hosted");
    } else {
        drawn_once(w);
        assert!(
            crate::shader::opened_for_test(w.surface()),
            "from shared textures"
        );
    }
    let old = w.surface().shader_renderer().expect("the device");
    assert!(old.remove_dx12_for_test(), "a DX12 device, removed");
    // Every holder lets go of a removed device before its replacement opens.
    drop(old);
    w.tick();
    w.window.damage.whole();
    // Nothing renders on a removed device: the frame that finds it ends the hosting, so no
    // visual of it stays over the window.
    w.paint();
    assert_eq!(w.host(), "drawn");
    assert!(!w.composed(), "its visual is out of the tree");
    assert!(!visual_shown_for_test(&w.fill), "its visual lets go");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let new = loop {
        w.surface().drain();
        if let Some(new) = w.surface().shader_renderer() {
            break new;
        }
        assert!(std::time::Instant::now() < end, "no replacement device");
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert!(!new.dx12_lost(), "the replacement is live");
    drop(new);
    let (shown, _) = w.run_until("hosted");
    assert_eq!(w.host(), "hosted", "hosted again on the replacement");
    assert!(shown, "every window frame showed the fill");
    let serial = serial_for_test(&w.fill);
    for _ in 0..20 {
        w.tick();
    }
    assert_ne!(
        serial_for_test(&w.fill),
        serial,
        "its visual is presented new frames"
    );
}

/// The backdrop behind a captured window: a solid window of the test's own
/// in Windows' topmost band, under the test window.
#[cfg(feature = "test-support")]
struct Backdrop(HWND);

/// Its color, BGRA as captured.
#[cfg(feature = "test-support")]
const BACKDROP: [u8; 4] = [0, 0xff, 0, 0xff];

#[cfg(feature = "test-support")]
impl Backdrop {
    /// Covers `window` and a margin, and puts `window` on top of it.
    fn under(window: HWND) -> Backdrop {
        use windows::{
            Win32::{
                Foundation::COLORREF,
                Graphics::Gdi::{CreateSolidBrush, UpdateWindow},
                System::LibraryLoader::GetModuleHandleW,
            },
            core::w,
        };

        // SAFETY: this module's own handle.
        let module = unsafe { GetModuleHandleW(None) }.expect("the module");
        let class = WNDCLASSW {
            lpfnWndProc: Some(backdrop_proc),
            hInstance: module.into(),
            // SAFETY: a solid brush the class keeps for the process's life.
            hbrBackground: unsafe { CreateSolidBrush(COLORREF(0x0000_ff00)) },
            lpszClassName: w!("NshHostingBackdrop"),
            ..Default::default()
        };
        // SAFETY: a class of static strings and a live module; a second registration fails harmlessly.
        let _ = unsafe { RegisterClassW(&raw const class) };
        let mut rect = RECT::default();
        // SAFETY: reads the test window's live bounds into a local.
        unsafe { GetWindowRect(window, &raw mut rect) }.expect("the window's bounds");
        let margin = 40;
        // SAFETY: a popup of the class above, owned by this thread.
        let backdrop = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("NshHostingBackdrop"),
                w!("backdrop"),
                WS_POPUP | WS_VISIBLE,
                rect.left - margin,
                rect.top - margin,
                rect.right - rect.left + 2 * margin,
                rect.bottom - rect.top + 2 * margin,
                None,
                None,
                Some(module.into()),
                None,
            )
        }
        .expect("the backdrop");
        // SAFETY: paints the class brush now; nothing pumps the backdrop's messages.
        let _ = unsafe { UpdateWindow(backdrop) };
        // SAFETY: raises the test's own window above the backdrop, unactivated.
        unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
        .expect("the window on top");
        Backdrop(backdrop)
    }
}

#[cfg(feature = "test-support")]
extern "system" fn backdrop_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the default handling of a message to the backdrop.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(feature = "test-support")]
impl Drop for Backdrop {
    fn drop(&mut self) {
        // SAFETY: destroys the test's own backdrop.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// `rect` (screen pixels) of one frame of its display, captured as the
/// brain does (Windows Graphics Capture of the monitor, the cursor left
/// out): only `rect` is copied off the GPU, and its pixels stay here.
#[cfg(feature = "test-support")]
fn capture(rect: RECT) -> Vec<[u8; 4]> {
    use std::time::{Duration, Instant};

    use windows::{
        Graphics::{
            Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
            DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        },
        Win32::{
            Graphics::{
                Direct3D11::{
                    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
                },
                Dxgi::IDXGIDevice,
                Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect},
            },
            System::WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
            },
        },
        core::Interface,
    };

    let gfx = crate::gfx::get().expect("the thread's devices");
    let dxgi: IDXGIDevice = gfx.d3d.cast().expect("a DXGI device");
    // SAFETY: wraps the thread's live device for WinRT.
    let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|d| d.cast())
        .expect("a WinRT device");
    // SAFETY: `rect` is a readable local; asks which monitor holds it.
    let monitor = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).expect("a small struct"),
        ..Default::default()
    };
    // SAFETY: `info` is writable and sized.
    assert!(
        unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool(),
        "a display holds the window"
    );
    let display = info.rcMonitor;
    assert!(
        rect.left >= display.left
            && rect.top >= display.top
            && rect.right <= display.right
            && rect.bottom <= display.bottom,
        "the window lies on one display"
    );
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .expect("capture");
    // SAFETY: `monitor` came from MonitorFromRect just now.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForMonitor(monitor) }.expect("the display's item");
    let size = item.Size().expect("its size");
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .expect("a frame pool");
    let session = pool.CreateCaptureSession(&item).expect("a session");
    // Without borderless access Windows draws its border on screen, never in the frame.
    let _ = session.SetIsBorderRequired(false);
    session
        .SetIsCursorCaptureEnabled(false)
        .expect("the cursor left out");
    session.StartCapture().expect("capturing");
    let end = Instant::now() + Duration::from_secs(2);
    let frame = loop {
        match pool.TryGetNextFrame() {
            Ok(frame) => break frame,
            Err(error) if error.code().is_ok() => {
                assert!(Instant::now() < end, "no display frame");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("a display frame: {error}"),
        }
    };
    let access: IDirect3DDxgiInterfaceAccess = frame
        .Surface()
        .and_then(|s| s.cast())
        .expect("the frame's surface");
    // SAFETY: WGC exposes the frame's live texture through this documented interface.
    let source: ID3D11Texture2D = unsafe { access.GetInterface() }.expect("its texture");
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `source` is live and `desc` writable.
    unsafe { source.GetDesc(&raw mut desc) };
    let width = u32::try_from(rect.right - rect.left).expect("a width");
    let height = u32::try_from(rect.bottom - rect.top).expect("a height");
    desc.Width = width;
    desc.Height = height;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = u32::try_from(D3D11_CPU_ACCESS_READ.0).expect("a flag");
    desc.MiscFlags = 0;
    let mut staging = None;
    // SAFETY: a CPU-readable texture of the source's format and the rectangle's size.
    unsafe {
        gfx.d3d
            .CreateTexture2D(&raw const desc, None, Some(&raw mut staging))
    }
    .expect("a staging texture");
    let staging = staging.expect("a staging texture");
    let left = u32::try_from(rect.left - display.left).expect("inside the display");
    let top = u32::try_from(rect.top - display.top).expect("inside the display");
    let region = D3D11_BOX {
        left,
        top,
        right: left + width,
        bottom: top + height,
        front: 0,
        back: 1,
    };
    // SAFETY: the thread's own immediate context.
    let context = unsafe { gfx.d3d.GetImmediateContext() }.expect("a context");
    // SAFETY: the box lies inside the display's texture and fits the staging one; one format.
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &source, 0, Some(&raw const region));
    }
    frame.Close().expect("the frame released");
    session.Close().expect("the session closed");
    pool.Close().expect("the pool closed");
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: subresource zero exists and is not mapped; `mapped` is writable.
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }
        .expect("the copy mapped");
    let pitch = usize::try_from(mapped.RowPitch).expect("a pitch");
    let (columns, rows) = (
        usize::try_from(width).expect("a width"),
        usize::try_from(height).expect("a height"),
    );
    let mut pixels = Vec::with_capacity(columns * rows);
    for y in 0..rows {
        // SAFETY: a mapped staging texture spans RowPitch bytes for each of its rows, at
        // least a row of pixels; nothing writes it while mapped.
        let bytes = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), columns * 4)
        };
        pixels.extend(bytes.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]));
    }
    // SAFETY: mapped above.
    unsafe { context.Unmap(&staging, 0) };
    pixels
}

/// A fill that stays orange (red full, no blue) while it reads the clock.
#[cfg(feature = "test-support")]
const ORANGE: &str = "fn shade(uv: vec2f) -> vec4f {\n    return vec4f(1.0, 0.5 + 0.25 * sin(nsh.time), 0.0, 1.0);\n}\n";

/// Kept out of capture as the dock is for a screen hold, a window whose fill
/// is hosted shows none of it, its visual included: a display capture of
/// its rectangle reads only the solid backdrop behind it. Before that, the
/// same capture reads the fill there, so it does see the window.
#[cfg(feature = "test-support")]
#[test]
#[ignore = "requires a GPU, Windows 10 2004 or later and a desktop nobody is using (two windows go on top for a second); run cargo test -p nsh-platform-windows --lib a_hosted_fill_stays_out_of_a_capture_its_window_is_kept_out_of -- --ignored"]
fn a_hosted_fill_stays_out_of_a_capture_its_window_is_kept_out_of() {
    use windows::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen};

    let w = Hosting::new(ORANGE).expect("a shader device");
    let _backdrop = Backdrop::under(w.window.hwnd);
    let _ = w.run_until("hosted");
    assert_eq!(w.host(), "hosted");
    let settle = || {
        for _ in 0..25 {
            w.tick();
        }
    };
    settle();
    let mut origin = POINT::default();
    // SAFETY: maps the test window's client origin into a local.
    assert!(unsafe { ClientToScreen(w.window.hwnd, &raw mut origin) }.as_bool());
    let scale = w.window.scale.get();
    let px = |points: f32| (points * scale).round() as i32;
    let width = px(200.0);
    let rect = RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + width,
        bottom: origin.y + px(140.0),
    };
    let at = |pixels: &[[u8; 4]], x: f32, y: f32| {
        pixels[usize::try_from(px(y) * width + px(x)).expect("inside")]
    };
    let shown = capture(rect);
    // The fill alone at (40, 40) points; the card covers it only from (60, 60).
    let fill = at(&shown, 40.0, 40.0);
    assert!(
        fill[2] >= 0xf0 && fill[0] <= 0x10,
        "the capture reads the hosted fill"
    );
    assert_eq!(
        at(&shown, 180.0, 10.0),
        BACKDROP,
        "and the backdrop around it"
    );
    // SAFETY: the test's own window, kept out of capture as Kumochi keeps the dock.
    unsafe { SetWindowDisplayAffinity(w.window.hwnd, WDA_EXCLUDEFROMCAPTURE) }
        .expect("kept out of capture");
    settle();
    assert_eq!(w.host(), "hosted", "still hosted while kept out");
    let kept_out = capture(rect);
    let seen = kept_out.iter().filter(|&&p| p != BACKDROP).count();
    assert_eq!(seen, 0, "pixels of {} not the backdrop", kept_out.len());
}
