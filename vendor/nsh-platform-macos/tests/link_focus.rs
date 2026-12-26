// Added for Kumochi: Tab stops at the links of a text, and Return opens one
// (docs/development/shell-nsh.md).
//! The keyboard on a text's links, read from the window's own focus: Tab and
//! Shift+Tab stop at each in text order, Return presses the one with the focus
//! and Space doesn't, an accessibility client is told which it is, and a link that
//! goes gives the focus up. AppKit views live on the main thread, so this test
//! runs without libtest's harness, on the process's own. Its window is never shown.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use nsh_core::{element::Root, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject},
        objc2_app_kit::{
            NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType,
            NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
    };

    /// What the page heard since the last look, in order.
    static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// Whether the second link is still there.
    static SECOND: AtomicBool = AtomicBool::new(true);

    fn heard(what: &str, name: &str) {
        HEARD
            .lock()
            .expect("the events")
            .push(format!("{what} {name}"));
    }

    fn button(name: &'static str) -> impl IntoElement {
        view()
            .w(px(80.0))
            .h(px(20.0))
            .label(name)
            .on_press(move |_: &PressEvent| heard("press", name))
    }

    #[component]
    fn Page() -> impl IntoElement {
        let second = signal(true);
        set_interval(Duration::from_millis(5), move || {
            let now = SECOND.load(Ordering::SeqCst);
            if now != second.get_untracked() {
                second.set(now);
            }
        });
        let link = |name: &'static str| {
            text(name)
                .on_press(move |_: &PressEvent| heard("press", name))
                .on_focus(move || heard("focus", name))
                .on_blur(move || heard("blur", name))
        };
        view()
            .size_full()
            .child(button("before"))
            .child(
                text("From the ")
                    .child(link("hills"))
                    .child(text(" to the "))
                    .child(when(move || second.get(), move || link("sea")))
                    .child(text(".")),
            )
            .child(button("after"))
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.01);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    /// A key, sent to the window as AppKit sends it.
    fn key(window: &NSWindow, code: u16, chars: &str, flags: NSEventModifierFlags) {
        let chars = NSString::from_str(chars);
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::new(0.0, 0.0),
                flags,
                0.0,
                window.windowNumber(),
                None,
                &chars,
                &chars,
                false,
                code,
            )
            .expect("a key event");
            window.sendEvent(&event);
        }
    }

    /// The label of what an accessibility client finds focused in `window`.
    fn focused(window: &NSWindow) -> String {
        let responder = window.firstResponder().expect("something has the focus");
        // SAFETY: NSAccessibility getters of a live view and its element.
        let label: Option<Retained<NSString>> = unsafe {
            let element: Option<Retained<AnyObject>> =
                msg_send![&*responder, accessibilityFocusedUIElement];
            element.and_then(|element| msg_send![&*element, accessibilityLabel])
        };
        label.map(|label| label.to_string()).unwrap_or_default()
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 160.0)),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: retained until closed below.
        unsafe { window.setReleasedWhenClosed(false) };
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (320, 160),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        app.load(Root::of::<Page>().into());
        let page = root.subviews().objectAtIndex(0);
        window.makeFirstResponder(Some(&page));

        let tab = || key(&window, 48, "\t", NSEventModifierFlags::empty());
        let back = || key(&window, 48, "\u{19}", NSEventModifierFlags::Shift);
        let take = || std::mem::take(&mut *HEARD.lock().expect("the events"));
        until("the page to mount", || {
            tab();
            focused(&window) == "before"
        });
        take();

        tab();
        assert_eq!(focused(&window), "hills", "Tab stops at the first link");
        tab();
        assert_eq!(focused(&window), "sea", "then at the second");
        tab();
        assert_eq!(focused(&window), "after", "then past the text");
        back();
        assert_eq!(focused(&window), "sea", "Shift+Tab comes back to the last");
        back();
        assert_eq!(focused(&window), "hills");
        back();
        assert_eq!(focused(&window), "before");
        tab();
        until("the links to hear the focus", || {
            HEARD.lock().expect("the events").len() >= 9
        });
        assert_eq!(
            take(),
            [
                "focus hills",
                "blur hills",
                "focus sea",
                "blur sea",
                "focus sea",
                "blur sea",
                "focus hills",
                "blur hills",
                "focus hills"
            ]
        );

        key(&window, 49, " ", NSEventModifierFlags::empty());
        key(&window, 36, "\r", NSEventModifierFlags::empty());
        until("the press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press hills"], "Return alone, once");
        assert_eq!(focused(&window), "hills", "the focus stays on the link");

        tab();
        SECOND.store(false, Ordering::SeqCst);
        until("the focus to leave a link that goes", || {
            focused(&window) != "sea"
        });
        take();
        key(&window, 36, "\r", NSEventModifierFlags::empty());
        tab();
        assert_eq!(focused(&window), "before", "Tab starts again at the top");
        key(&window, 36, "\r", NSEventModifierFlags::empty());
        until("the press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press before"], "Return pressed nothing between");

        app.stop();
        window.close();
        println!("link_focus: ok");
    }
}
