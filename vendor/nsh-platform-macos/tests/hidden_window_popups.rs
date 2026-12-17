// Added for Kumochi: a window off the screen shows no overlay panel (docs/development/shell-nsh.md).
//! Which windows show their overlays beyond them. An anchored overlay goes
//! in a panel of its own, a child window of the window it belongs to
//! (`popup.rs`). AppKit takes a window's child windows off the screen and
//! brings them back with it, but a panel ordered front beside a window that
//! is hidden or in the Dock shows there alone: the overlay of such a window
//! shows when the window does, as on Windows. A real `AppView` in a window
//! made as a host app makes one. Each case waits for the menu's panel to be
//! attached before it says anything of the screen, and nothing in it needs
//! AppKit's event dispatcher: the run loop alone runs. AppKit windows live
//! on the main thread, so this test runs without libtest's harness, on the
//! process's own, and it puts a window on the screen. Its arguments pick
//! the cases to run (`hidden`, `minimized`, `hides`, `minimizes`); none
//! runs all.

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
        view().size_full().child(
            overlay().anchor_point(|| point(px(40.0), px(40.0))).child(
                view()
                    .test_id("menu")
                    .w(px(120.0))
                    .h(px(60.0))
                    .bg(rgb(0x3366cc)),
            ),
        )
    }

    /// Runs the main run loop until `done` holds, for at most 5 s.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    /// Whether `view` or a view under it has accessibility identifier `id`.
    fn has(view: &NSView, id: &str) -> bool {
        view.accessibilityIdentifier()
            .is_some_and(|i| i.to_string() == id)
            || view.subviews().iter().any(|v| has(&v, id))
    }

    /// The menu's panel, on the screen or not: the child window of `window`
    /// that holds the menu.
    fn menu_panel(window: &NSWindow) -> Option<Retained<NSWindow>> {
        let children = window.childWindows()?;
        children
            .iter()
            .find(|w| w.contentView().is_some_and(|v| has(&v, "menu")))
    }

    /// Whether `panel` is the menu's panel, and `window`'s only child.
    fn attached(window: &NSWindow, panel: &NSWindow) -> bool {
        window.childWindows().is_some_and(|c| c.len() == 1)
            && menu_panel(window).is_some_and(|p| std::ptr::eq::<NSWindow>(&*p, panel))
    }

    /// Runs the page until its menu has a panel, and returns it. A batch
    /// after the first mount's makes the panel, however late it comes:
    /// nothing is said of the screen before the panel exists.
    fn attached_menu(window: &NSWindow) -> Retained<NSWindow> {
        until("the menu's panel to attach", || {
            menu_panel(window).is_some()
        });
        let panel = menu_panel(window).expect("the menu's panel");
        assert!(attached(window, &panel), "the menu has more than one panel");
        panel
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
        // SAFETY: the fixture holds its own retain, which `close` must not
        // release.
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

    /// The menu mounts in a window that was never shown.
    fn hidden(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        app.load(Root::of::<Page>().into());
        let panel = attached_menu(&window);
        assert!(
            !window.isVisible() && !panel.isVisible(),
            "a hidden window's menu is on the screen"
        );
        window.orderFrontRegardless();
        until("the menu to show with its window", || {
            window.isVisible() && panel.isVisible()
        });
        assert!(attached(&window, &panel), "the menu changed panels");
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
        app.load(Root::of::<Page>().into());
        let panel = attached_menu(&window);
        assert!(
            window.isMiniaturized() && !panel.isVisible(),
            "a minimized window's menu is on the screen"
        );
        window.deminiaturize(None);
        until("the menu to show with its window", || {
            !window.isMiniaturized() && window.isVisible() && panel.isVisible()
        });
        assert!(attached(&window, &panel), "the menu changed panels");
        app.stop();
        window.close();
        println!("hidden_window_popups: minimized: ok");
    }

    /// A window hides with its menu open, and shows again.
    fn hides(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        window.orderFrontRegardless();
        app.load(Root::of::<Page>().into());
        let panel = attached_menu(&window);
        until("the menu to show", || panel.isVisible());
        window.orderOut(None);
        until("the menu to leave the screen with its window", || {
            !window.isVisible() && !panel.isVisible()
        });
        assert!(
            attached(&window, &panel),
            "the hidden window let its panel go"
        );
        window.orderFrontRegardless();
        until("the menu to come back with its window", || {
            window.isVisible() && panel.isVisible()
        });
        assert!(attached(&window, &panel), "the menu changed panels");
        app.stop();
        window.close();
        println!("hidden_window_popups: hides: ok");
    }

    /// A window goes to the Dock with its menu open, and comes back.
    fn minimizes(mtm: MainThreadMarker) {
        let (window, app) = window(mtm);
        window.orderFrontRegardless();
        app.load(Root::of::<Page>().into());
        let panel = attached_menu(&window);
        until("the menu to show", || panel.isVisible());
        window.miniaturize(None);
        until("the menu to leave the screen with its window", || {
            window.isMiniaturized() && !panel.isVisible()
        });
        assert!(
            attached(&window, &panel),
            "the minimized window let its panel go"
        );
        window.deminiaturize(None);
        until("the menu to come back with its window", || {
            !window.isMiniaturized() && window.isVisible() && panel.isVisible()
        });
        assert!(attached(&window, &panel), "the menu changed panels");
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
