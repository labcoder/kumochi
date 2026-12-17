// Added for Kumochi: a window off the screen shows no overlay panel (docs/development/shell-nsh.md).
//! Which windows show their overlays beyond them. An anchored overlay goes
//! in a panel of its own, a child window of the window it belongs to
//! (`popup.rs`). AppKit takes a window's child windows off the screen and
//! brings them back with it, but a panel ordered front beside a window that
//! is hidden or in the Dock shows there alone: the overlay of such a window
//! shows when the window does, as on Windows. A real `AppView` in a window
//! made as a host app makes one. AppKit windows live on the main thread, so
//! this test runs without libtest's harness, on the process's own, and it
//! puts a window on the screen. Its arguments pick the cases to run
//! (`hidden`, `minimized`, `hides`, `minimizes`); none runs all.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        rc::Rc,
        time::{Duration, Instant},
    };

    use nsh_core::{element::Root, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
    };

    /// A page with a menu open at a point of it: an anchored overlay.
    #[component]
    fn Page() -> impl IntoElement {
        view().test_id("page").size_full().child(
            overlay()
                .anchor_point(|| point(px(40.0), px(40.0)))
                .child(view().w(px(120.0)).h(px(60.0)).bg(rgb(0x3366cc))),
        )
    }

    /// Runs the main run loop for `seconds`.
    fn spin(seconds: f64) {
        let soon = NSDate::dateWithTimeIntervalSinceNow(seconds);
        NSRunLoop::currentRunLoop().runUntilDate(&soon);
    }

    /// Runs the main run loop until `done` holds, for at most 5 s.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            spin(0.02);
        }
    }

    /// Whether `view` or a view under it has accessibility identifier `id`.
    fn has(view: &NSView, id: &str) -> bool {
        view.accessibilityIdentifier()
            .is_some_and(|i| i.to_string() == id)
            || view.subviews().iter().any(|v| has(&v, id))
    }

    /// How many panels show: the process's windows on the screen, `window`
    /// aside.
    fn panels(mtm: MainThreadMarker, window: &NSWindow) -> usize {
        NSApplication::sharedApplication(mtm)
            .windows()
            .iter()
            .filter(|w| w.isVisible() && !std::ptr::eq::<NSWindow>(&**w, window))
            .count()
    }

    /// A window not yet on the screen, and the `AppView` in it, its app not
    /// yet loaded.
    fn window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Rc<AppView>) {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0));
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (400, 300),
                ..AppOptions::default()
            },
        );
        window.setContentView(Some(&app.view()));
        (window, app)
    }

    /// Loads the page and runs it past its first mount: the core hears its
    /// overlays' area after the first batch, and places the menu in it with
    /// the next.
    fn load(app: &AppView) {
        app.load(Root::of::<Page>().into());
        let view = app.view();
        until("the first mount", || has(&view, "page"));
        spin(0.5);
    }

    /// The menu mounts in a window that was never shown.
    fn hidden(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        load(&app);
        assert_eq!(
            panels(mtm, &window),
            0,
            "a hidden window's menu shows in a panel"
        );
        window.orderFrontRegardless();
        until("the shown window's menu to show in its panel", || {
            panels(mtm, &window) == 1
        });
        app.stop();
        window.close();
        println!("hidden_window_popups: hidden: ok");
    }

    /// The menu mounts in a window that is in the Dock.
    fn minimized(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        window.orderFrontRegardless();
        window.miniaturize(None);
        until("the window to minimize", || window.isMiniaturized());
        load(&app);
        assert_eq!(
            panels(mtm, &window),
            0,
            "a minimized window's menu shows in a panel"
        );
        window.deminiaturize(None);
        until("the restored window's menu to show in its panel", || {
            panels(mtm, &window) == 1
        });
        app.stop();
        window.close();
        println!("hidden_window_popups: minimized: ok");
    }

    /// A window hides with its menu open, and shows again.
    fn hides(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        window.orderFrontRegardless();
        load(&app);
        until("the menu to show in its panel", || {
            panels(mtm, &window) == 1
        });
        window.orderOut(None);
        until("the hidden window's panel to go", || {
            panels(mtm, &window) == 0
        });
        spin(0.5);
        assert_eq!(panels(mtm, &window), 0, "a hidden window's panel is back");
        window.orderFrontRegardless();
        until("the panel to come back with its window", || {
            panels(mtm, &window) == 1
        });
        app.stop();
        window.close();
        println!("hidden_window_popups: hides: ok");
    }

    /// A window goes to the Dock with its menu open, and comes back.
    fn minimizes(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        window.orderFrontRegardless();
        load(&app);
        until("the menu to show in its panel", || {
            panels(mtm, &window) == 1
        });
        window.miniaturize(None);
        until("the minimized window's panel to go", || {
            window.isMiniaturized() && panels(mtm, &window) == 0
        });
        spin(0.5);
        assert_eq!(
            panels(mtm, &window),
            0,
            "a minimized window's panel is back"
        );
        window.deminiaturize(None);
        until("the panel to come back with its window", || {
            panels(mtm, &window) == 1
        });
        app.stop();
        window.close();
        println!("hidden_window_popups: minimizes: ok");
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let cases: Vec<String> = std::env::args().skip(1).collect();
        let runs = |case: &str| cases.is_empty() || cases.iter().any(|c| c == case);
        if runs("hidden") {
            hidden(mtm);
        }
        if runs("minimized") {
            minimized(mtm);
        }
        if runs("hides") {
            hides(mtm);
        }
        if runs("minimizes") {
            minimizes(mtm);
        }
    }
}
