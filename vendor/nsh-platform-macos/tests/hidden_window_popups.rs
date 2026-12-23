// Added for Kumochi: a window off the screen shows no overlay panel, and its panel holding the
// focus takes the keyboard when the window does; a covered window reports the app hiding (docs/development/shell-nsh.md).
//! Which windows show their overlays beyond them. An anchored overlay goes
//! in a panel of its own, a child window of the window it belongs to
//! (`popup.rs`). AppKit takes a window's child windows off the screen and
//! brings them back with it, but a panel ordered front beside a window that
//! is hidden or in the Dock shows there alone: the overlay of such a window
//! shows when the window does, as on Windows. A real `AppView` in a window
//! made as a host app makes one. Each case waits for the menu's panel to be
//! attached before it says anything of the screen. AppKit windows live on
//! the main thread, so this test runs without libtest's harness, on the
//! process's own, and it puts a window on the screen. Its arguments pick
//! the cases to run (`hidden`, `minimized`, `hides`, `minimizes`,
//! `app_hidden`, `covered_hidden`, `typing_hidden`, `typing_minimized`);
//! none runs all but the typing cases.
//!
//! The typing cases: a field focused in the menu of a window off the screen
//! takes typing once the window shows and becomes key, with no click, while
//! another window keeps the keyboard until then. They need the app in
//! front, which a hosted macOS runner refuses, so they run only when named:
//! `cargo test -p nsh-platform-macos --test hidden_window_popups --
//! typing_hidden typing_minimized`, on a Mac at a desk nobody is using. Their
//! keys go through the app's own `sendEvent:`.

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
        sync::Mutex,
        time::{Duration, Instant},
    };

    use nsh_base::input;
    use nsh_core::{
        element::{
            Root,
            desktop::{current_window, window as own_window},
        },
        prelude::*,
    };
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
            NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSView,
            NSWindow, NSWindowOcclusionState, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
    };

    /// What the menu's field holds, as its changes report it (on the
    /// core's thread).
    static TYPED: Mutex<String> = Mutex::new(String::new());

    fn typed() -> String {
        TYPED.lock().expect("the field's text").clone()
    }

    /// A page with a menu open at a point of it, holding a field focused as
    /// it appears.
    #[component]
    fn FieldPage() -> impl IntoElement {
        view().size_full().child(
            overlay().anchor_point(|| point(px(40.0), px(40.0))).child(
                view().test_id("menu").w(px(200.0)).h(px(60.0)).child(
                    input()
                        .test_id("field")
                        .w(px(180.0))
                        .h(px(32.0))
                        .auto_focus(true)
                        .on_change(|text: &str| *TYPED.lock().expect("the field's text") = text.to_owned()),
                ),
            ),
        )
    }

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

    /// Whether the window of the app's own shows, as its state says it.
    static SHOWS: Mutex<Option<bool>> = Mutex::new(None);

    fn shows() -> Option<bool> {
        *SHOWS.lock().expect("the window's state")
    }

    /// A page that opens a window of the app's own.
    #[component]
    fn Opener() -> impl IntoElement {
        own_window()
            .title("own")
            .default_size(size(px(200.0), px(120.0)))
            .content(|| {
                let window = current_window();
                effect(move || {
                    *SHOWS.lock().expect("the window's state") =
                        window.state().map(|state| state.visible);
                });
                view()
            })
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

    /// Runs the app's events until `done` holds, for at most 5 s: the
    /// activation and key-window changes come as events.
    fn dispatching(app: &NSApplication, what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            // SAFETY: AppKit's immutable default run-loop mode.
            let mode = unsafe { NSDefaultRunLoopMode };
            if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&NSDate::dateWithTimeIntervalSinceNow(0.02)),
                mode,
                true,
            ) {
                app.sendEvent(&event);
            }
            app.updateWindows();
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

    /// The view with accessibility identifier `id` under `view`.
    fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
        if view.accessibilityIdentifier().is_some_and(|i| i.to_string() == id) {
            return Some(view.retain());
        }
        view.subviews().iter().find_map(|v| find(&v, id))
    }

    /// Whether `window`'s first responder is the menu's field or in it.
    fn field_focused(window: &NSWindow) -> bool {
        let field = window.contentView().and_then(|v| find(&v, "field"));
        field.is_some_and(|field| {
            window.firstResponder().is_some_and(|r| {
                r.downcast_ref::<NSView>()
                    .is_some_and(|v| v.isDescendantOf(&field))
            })
        })
    }

    /// Presses `key` as the app hands keys out: to its key window.
    fn press(app: &NSApplication, key: &str) {
        let window = app.keyWindow().expect("a key window");
        let chars = NSString::from_str(key);
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::new(0.0, 0.0),
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                &chars,
                &chars,
                false,
                40,
            )
            .expect("a key event");
            app.sendEvent(&event);
        }
    }

    /// Another window of the app, key: it keeps the keyboard until the
    /// window off the screen shows.
    fn other_key(mtm: MainThreadMarker, app: &NSApplication) -> Retained<NSWindow> {
        let (other, _) = window(mtm);
        other.setFrameOrigin(NSPoint::new(440.0, 0.0));
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        other.makeKeyAndOrderFront(None);
        app.activate();
        dispatching(app, "the other window to be key", || other.isKeyWindow());
        other
    }

    /// The field focused in a menu that mounted off the screen: the other
    /// window keeps the keyboard and the panel isn't on the screen; then
    /// `show` brings the window back and makes it key, and typing reaches the
    /// field with no click.
    fn typing(
        mtm: MainThreadMarker,
        case: &str,
        hide: impl FnOnce(&NSWindow),
        show: impl FnOnce(&NSWindow),
    ) {
        let app = NSApplication::sharedApplication(mtm);
        let other = other_key(mtm, &app);
        let (window, view) = window(mtm);
        hide(&window);
        TYPED.lock().expect("the field's text").clear();
        view.load(Root::of::<FieldPage>().into());
        let panel = attached_menu(&window);
        dispatching(&app, "the field to take the focus", || field_focused(&panel));
        assert!(!panel.isVisible(), "{case}: the menu is on the screen");
        assert!(other.isKeyWindow(), "{case}: the other window lost the keyboard");
        show(&window);
        dispatching(&app, "the menu to show with its window", || {
            !window.isMiniaturized() && window.isVisible() && panel.isVisible()
        });
        dispatching(&app, "the window to take the keyboard", || !other.isKeyWindow());
        press(&app, "k");
        dispatching(&app, "the field to take the typing", || {
            typed() == "k"
        });
        view.stop();
        window.close();
        other.close();
        println!("hidden_window_popups: {case}: ok");
    }

    /// The app hides (Hide Kumochi), the menu mounts, and the app unhides:
    /// the menu stays off the screen while hidden and comes back with its
    /// window.
    fn app_hidden(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        let (window, view) = window(mtm);
        window.orderFrontRegardless();
        dispatching(&app, "the window to show", || window.isVisible());
        app.hide(None);
        dispatching(&app, "the app to hide", || app.isHidden() && !window.isVisible());
        view.load(Root::of::<Page>().into());
        let panel = attached_menu(&window);
        assert!(!panel.isVisible(), "a hidden app's menu is on the screen");
        app.unhide(None);
        dispatching(&app, "the menu to come back with its window", || {
            !app.isHidden() && window.isVisible() && panel.isVisible()
        });
        assert!(attached(&window, &panel), "the menu changed panels");
        view.stop();
        window.close();
        println!("hidden_window_popups: app_hidden: ok");
    }

    /// The app hides while a window of its own is covered and not key: no
    /// notification of the window's says so, and its state still does.
    fn covered_hidden(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        let (host, view) = window(mtm);
        view.load(Root::of::<Opener>().into());
        dispatching(&app, "the window to show", || shows() == Some(true));
        let own = app
            .windows()
            .iter()
            .find(|w| w.title().to_string() == "own")
            .expect("the window");
        let covered =
            || !own.occlusionState().contains(NSWindowOcclusionState::Visible);
        dispatching(&app, "the window to be seen", || !covered());
        let (cover, _) = window(mtm);
        // It stays, as another app's window would, and leaves no corner to see.
        cover.setCanHide(false);
        let under = own.frame();
        cover.setFrame_display(
            NSRect::new(
                NSPoint::new(under.origin.x - 40.0, under.origin.y - 40.0),
                NSSize::new(under.size.width + 80.0, under.size.height + 80.0),
            ),
            true,
        );
        cover.makeKeyAndOrderFront(None);
        cover.orderFrontRegardless();
        dispatching(&app, "the window to be covered and not key", || {
            !own.isKeyWindow() && covered()
        });
        assert_eq!(shows(), Some(true), "a covered window shows");
        app.hide(None);
        dispatching(&app, "the window's state to say it hid", || {
            app.isHidden() && shows() == Some(false)
        });
        app.unhide(None);
        dispatching(&app, "the window's state to say it shows", || {
            !app.isHidden() && shows() == Some(true)
        });
        view.stop();
        cover.close();
        host.close();
        println!("hidden_window_popups: covered_hidden: ok");
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let cases: Vec<String> = std::env::args().skip(1).collect();
        let named = |case: &str| cases.iter().any(|c| c == case);
        let runs = |case: &str| cases.is_empty() || named(case);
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
        if named("typing_hidden") {
            typing(mtm, "typing_hidden", |_| {}, |w| w.makeKeyAndOrderFront(None));
        }
        if named("typing_minimized") {
            typing(
                mtm,
                "typing_minimized",
                |w| {
                    w.orderFrontRegardless();
                    w.miniaturize(None);
                    until("the window to minimize", || w.isMiniaturized());
                },
                |w| {
                    w.deminiaturize(None);
                    w.makeKeyWindow();
                },
            );
        }
        if runs("app_hidden") {
            app_hidden(mtm);
        }
        if runs("covered_hidden") {
            covered_hidden(mtm);
        }
    }
}
