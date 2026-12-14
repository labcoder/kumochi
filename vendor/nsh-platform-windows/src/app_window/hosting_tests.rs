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
    bitmaps_for_test, host_for_test, promoting_for_test, serial_for_test, visual_shown_for_test,
};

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
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};

        crate::gfx::get().ok()?;
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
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

/// Once the fill stays put for a few of its frames, the window composes its
/// visual (below the card's layer) and stops drawing it, and its frames ask
/// for no window frame; every window frame shows it on the way there.
#[test]
fn a_settled_fill_is_composed_and_its_frames_ask_for_no_window_frame() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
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
fn a_promoted_fill_is_drawn_until_its_window_places_its_visual() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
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
fn a_promoting_fill_its_visual_shows_is_composed_not_drawn() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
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
fn a_hidden_window_ends_its_fills_hosting() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
    let _ = w.run_until("hosted");
    release_surface(&w.window);
    assert_eq!(w.host(), "drawn");
    assert!(!visual_shown_for_test(&w.fill), "no visual shows it");
}

/// A hosted fill its window no longer draws (out of the frame) leaves the
/// composition and is drawn when it comes back.
#[test]
fn a_hosted_fill_the_window_stops_drawing_is_dropped() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
    let _ = w.run_until("hosted");
    w.fill.state_mut().frame = bounds(20.0, 20.0, 0.0, 60.0);
    w.window.damage.whole();
    w.paint();
    assert_eq!(w.host(), "drawn");
    assert!(!w.composed(), "its visual is out of the tree");
}

/// A fill that moves is drawn again by its window, and every window frame
/// shows it while it leaves its visual.
#[test]
fn a_moved_fill_is_drawn_again_and_shown_on_the_way() {
    let Some(w) = Hosting::new(MOVING) else {
        return;
    };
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

/// A fill whose frames do not change (it reads no clock) renders once and
/// is never hosted, however many window frames it stays put for.
#[test]
fn a_fill_that_renders_once_is_never_hosted() {
    let still = "fn shade(uv: vec2f) -> vec4f {\n    return vec4f(uv, 0.0, 1.0);\n}\n";
    let Some(w) = Hosting::new(still) else {
        return;
    };
    for _ in 0..40 {
        w.tick();
        w.window.damage.whole();
        w.paint();
    }
    assert_eq!(w.host(), "drawn");
}

/// What keeps a settled fill drawn, one case each: its frames' pixels are
/// not the window's (another scale), it has a child, a border, an outline,
/// a turn, a clipping ancestor with rounded corners, a view reads what is
/// behind it.
#[test]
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
        let Some(w) = Hosting::new(MOVING) else {
            return;
        };
        let _kept = make(&w);
        for _ in 0..60 {
            w.tick();
            w.window.damage.whole();
            w.paint();
        }
        assert_eq!(w.host(), "drawn", "{case}");
    }
}
