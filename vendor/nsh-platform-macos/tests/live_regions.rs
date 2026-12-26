// Added for Kumochi: a changed text in a live region is announced, once, from the window on the
// screen (docs/development/shell-nsh.md).
//! What the backend has VoiceOver read of live regions. Two windows show the
//! same state, as an app that keeps a hidden window mounted has them, and a
//! change is announced from the one on the screen alone. The announcements
//! are heard where they leave the backend: this binary defines
//! `NSAccessibilityPostNotificationWithUserInfo`, which the linker takes over
//! AppKit's. AppKit views live on the main thread, so this test runs without
//! libtest's harness, on the process's own, and it puts small windows on the
//! screen. It says nothing of what VoiceOver speaks.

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

    use nsh_core::{AccessibilityValue, LiveRegion, element::Root, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained, runtime::AnyObject},
        objc2_app_kit::{
            NSAccessibility, NSAccessibilityAnnouncementKey,
            NSAccessibilityAnnouncementRequestedNotification, NSApplication, NSBackingStoreType,
            NSView, NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSDictionary, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
    };

    /// What both windows show.
    #[derive(Clone, Copy, PartialEq)]
    struct Shown {
        /// A text in a live region.
        status: &'static str,
        /// A text in a live region that reads "minutes remaining" after it.
        left: &'static str,
        /// The label of a live region that holds no text.
        badge: &'static str,
        /// The status is hidden from VoiceOver with the view around it.
        hidden: bool,
    }

    static SHOWN: Mutex<Shown> = Mutex::new(Shown {
        status: "Saved",
        left: "42",
        badge: "One new",
        hidden: false,
    });

    /// What the backend announced and no check has taken yet.
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[unsafe(no_mangle)]
    extern "C-unwind" fn NSAccessibilityPostNotificationWithUserInfo(
        _element: &AnyObject,
        notification: &NSString,
        info: Option<&NSDictionary<NSString, AnyObject>>,
    ) {
        // SAFETY: immutable AppKit constants.
        let (requested, key) = unsafe {
            (
                NSAccessibilityAnnouncementRequestedNotification,
                NSAccessibilityAnnouncementKey,
            )
        };
        if notification == requested {
            let text = info
                .and_then(|info| info.objectForKey(key))
                .and_then(|text| text.downcast::<NSString>().ok())
                .expect("an announcement's text");
            SAID.lock()
                .expect("the announcements")
                .push(text.to_string());
        }
    }

    #[component]
    fn Page() -> impl IntoElement {
        let shown = signal(*SHOWN.lock().expect("the state"));
        set_interval(Duration::from_millis(5), move || {
            let now = *SHOWN.lock().expect("the state");
            if now != shown.get_untracked() {
                shown.set(now);
            }
        });
        view()
            .size_full()
            .child(
                view()
                    .test_id("region")
                    .accessibility_live_region(|| LiveRegion::Polite)
                    .accessibility_elements_hidden(move || shown.get().hidden)
                    .child(text(move || shown.get().status).test_id("status")),
            )
            .child(
                text(move || shown.get().left)
                    .test_id("left")
                    .accessibility_live_region(|| LiveRegion::Polite)
                    .accessibility_value(Some(AccessibilityValue {
                        text: Some("minutes remaining".into()),
                        ..AccessibilityValue::default()
                    })),
            )
            .child(
                view()
                    .test_id("badge")
                    .w(px(20.0))
                    .h(px(20.0))
                    .label(move || shown.get().badge)
                    .accessibility_live_region(|| LiveRegion::Polite),
            )
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    /// The view with accessibility identifier `id` under `view`.
    fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
        if view
            .accessibilityIdentifier()
            .is_some_and(|i| i.to_string() == id)
        {
            return Some(view.retain());
        }
        view.subviews().iter().find_map(|v| find(&v, id))
    }

    /// Whether VoiceOver would find `shown` under `root`.
    fn reads(root: &NSView, shown: Shown) -> bool {
        let value = |id: &str| {
            let value = find(root, id)?.accessibilityValue()?;
            value.downcast::<NSString>().ok().map(|v| v.to_string())
        };
        value("status").unwrap_or_default() == shown.status
            && value("left") == Some(format!("{}, minutes remaining", shown.left))
            && find(root, "badge")
                .and_then(|v| v.accessibilityLabel())
                .is_some_and(|l| l.to_string() == shown.badge)
            && find(root, "region").is_some_and(|v| v.isAccessibilityHidden() == shown.hidden)
    }

    /// A window not yet on the screen, and the page in it.
    fn window(mtm: MainThreadMarker, x: f64) -> (Retained<NSWindow>, Rc<AppView>) {
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(x, 0.0), NSSize::new(240.0, 120.0)),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: retained until closed below.
        unsafe { window.setReleasedWhenClosed(false) };
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (240, 120),
                ..AppOptions::default()
            },
        );
        window.setContentView(Some(&app.view()));
        app.load(Root::of::<Page>().into());
        (window, app)
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let (one, one_app) = window(mtm, 0.0);
        let (two, two_app) = window(mtm, 260.0);
        one.orderFrontRegardless();
        until("the first window to show", || one.isVisible());

        // Makes `change`, waits for both windows to have it, and takes what
        // was announced.
        let said = |change: fn(&mut Shown)| {
            let now = {
                let mut shown = SHOWN.lock().expect("the state");
                change(&mut shown);
                *shown
            };
            until("the change in both windows", || {
                reads(&one_app.view(), now) && reads(&two_app.view(), now)
            });
            std::mem::take(&mut *SAID.lock().expect("the announcements"))
        };
        let nothing = [""; 0];

        assert!(!two.isVisible(), "the second window is on the screen");
        assert_eq!(said(|_| {}), nothing, "as it mounts");
        assert_eq!(said(|s| s.status = "Saving…"), ["Saving…"]);
        assert_eq!(said(|s| s.status = ""), nothing, "an empty text");
        assert_eq!(said(|s| s.status = "Not saved"), ["Not saved"]);
        assert_eq!(said(|s| s.left = "41"), ["41, minutes remaining"]);
        assert_eq!(said(|s| s.badge = "Two new"), ["Two new"]);

        assert_eq!(said(|s| s.hidden = true), nothing, "as it hides");
        assert_eq!(said(|s| s.status = "Saved"), nothing, "a hidden region");
        assert_eq!(said(|s| s.hidden = false), nothing, "as it shows");

        // The other window takes its place on the screen.
        one.orderOut(None);
        two.orderFrontRegardless();
        until("the windows to change places", || {
            !one.isVisible() && two.isVisible()
        });
        assert_eq!(said(|s| s.status = "Saving…"), ["Saving…"]);

        two_app.view().setHidden(true);
        assert_eq!(said(|s| s.status = "Not saved"), nothing, "a hidden view");
        two_app.view().setHidden(false);

        two.miniaturize(None);
        until("the window to minimize", || {
            two.isMiniaturized() && !two.isVisible()
        });
        assert_eq!(said(|s| s.status = "Saved"), nothing, "in the Dock");
        assert_eq!(said(|s| s.badge = "One new"), nothing, "in the Dock");

        for (window, app) in [(one, one_app), (two, two_app)] {
            app.stop();
            window.close();
        }
        println!("live_regions: ok");
    }
}
