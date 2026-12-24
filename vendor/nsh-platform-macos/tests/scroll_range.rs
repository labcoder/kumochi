// Added for Kumochi: a scroll view whose height changes over the same content stays within it, and a
// focus scroll ends on a target that moved while it ran (docs/development/shell-nsh.md).
//! A page that hides gives its scroll view no height, so all of the content is
//! range, and one scrolled to its end there is past its end once the page
//! shows again. The view goes back to its end, and one whose offset is still
//! within the content stays where it is. A control that gets the focus and
//! moves while the view scrolls to it ends in view too. AppKit views live on the main thread,
//! so this test runs without libtest's harness, on the process's own, and it
//! puts a window on the screen.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        sync::atomic::{AtomicU8, AtomicU32, Ordering},
        time::{Duration, Instant},
    };

    use nsh_core::{element::Root, geometry::point, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
    };

    const CONTENT: u32 = 279;

    /// The scroll view's height, and where to scroll it (points).
    static HEIGHT: AtomicU32 = AtomicU32::new(100);
    static SCROLL_TO: AtomicU32 = AtomicU32::new(0);
    /// The offset its last `on_scroll` reported.
    static REPORTED: AtomicU32 = AtomicU32::new(0);

    #[component]
    fn Page() -> impl IntoElement {
        let list = element_ref();
        let height = signal(100_u32);
        let scrolled = std::cell::Cell::new(0_u32);
        set_interval(Duration::from_millis(5), move || {
            let tall = HEIGHT.load(Ordering::SeqCst);
            if tall != height.get_untracked() {
                height.set(tall);
            }
            let to = SCROLL_TO.load(Ordering::SeqCst);
            if to != scrolled.replace(to) {
                list.scroll_to(point(px(0.0), px(to as f32)), false);
            }
        });
        view().size_full().child(
            scroll()
                .element_ref(&list)
                .test_id("list")
                .w(px(200.0))
                .h(move || px(height.get() as f32))
                .on_scroll(|e: &ScrollEvent| {
                    REPORTED.store(e.offset.y.0.round() as u32, Ordering::SeqCst);
                })
                .child(
                    view()
                        .test_id("content")
                        .w(px(200.0))
                        .h(px(CONTENT as f32))
                        .flex_shrink_0(),
                ),
        )
    }

    /// What [`Target`]'s interval does next: 1 scrolls past the target, 2
    /// focuses it, 3 moves it down by 200 points.
    static STEP: AtomicU8 = AtomicU8::new(0);

    #[component]
    fn Target() -> impl IntoElement {
        let (list, target) = (element_ref(), element_ref());
        let above = signal(300.0_f32);
        set_interval(Duration::from_millis(5), move || {
            match STEP.swap(0, Ordering::SeqCst) {
                1 => list.scroll_to(point(px(0.0), px(400.0)), false),
                2 => target.focus(),
                3 => above.set(500.0),
                _ => {}
            }
        });
        let block = || view().w(px(200.0)).flex_shrink_0();
        view().size_full().child(
            scroll()
                .element_ref(&list)
                .test_id("list")
                .w(px(200.0))
                .h(px(100.0))
                .on_scroll(|e: &ScrollEvent| {
                    REPORTED.store(e.offset.y.0.round() as u32, Ordering::SeqCst);
                })
                .child(block().test_id("content").h(move || px(above.get())))
                .child(
                    block()
                        .test_id("target")
                        .h(px(24.0))
                        .focusable(true)
                        .element_ref(&target),
                )
                .child(block().h(px(900.0))),
        )
    }

    fn pump() {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            pump();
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

    /// How far the content's top is above the scroll view's, on the screen.
    fn offset(root: &NSView) -> Option<f64> {
        above(root, "content")
    }

    fn above(root: &NSView, id: &str) -> Option<f64> {
        let (list, content) = (find(root, "list")?, find(root, id)?);
        let top = |view: &NSView| {
            let rect = view.convertRect_toView(view.bounds(), None);
            rect.origin.y + rect.size.height
        };
        Some((top(&content) - top(&list)).round())
    }

    /// Gives the scroll view `height` and waits for its offset to settle.
    fn resize(root: &NSView, height: u32) {
        HEIGHT.store(height, Ordering::SeqCst);
        until("the scroll view's new height", || {
            find(root, "list").is_some_and(|v| v.frame().size.height == f64::from(height))
        });
        for _ in 0..15 {
            pump();
        }
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 200.0)),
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
                size: (240, 200),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        window.orderFrontRegardless();
        app.load(Root::of::<Page>().into());
        until("the first mount", || offset(&root) == Some(0.0));

        SCROLL_TO.store(60, Ordering::SeqCst);
        until("the reader's scroll", || offset(&root) == Some(60.0));
        for height in [0, 100, 150, 100] {
            resize(&root, height);
            if height > 0 {
                assert_eq!(offset(&root), Some(60.0), "{height} points tall");
            }
        }

        resize(&root, 0);
        SCROLL_TO.store(CONTENT, Ordering::SeqCst);
        until("the scroll to the hidden end", || {
            REPORTED.load(Ordering::SeqCst) == CONTENT
        });
        resize(&root, 100);
        assert_eq!(offset(&root), Some(179.0), "shown again");
        resize(&root, 150);
        assert_eq!(offset(&root), Some(129.0), "taller");

        app.stop();

        let app = AppView::new(
            mtm,
            AppOptions {
                size: (240, 200),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        app.load(Root::of::<Target>().into());
        until("the second mount", || offset(&root) == Some(0.0));
        STEP.store(1, Ordering::SeqCst);
        // Out of view, but near enough to have been made.
        until("the scroll past the target", || {
            REPORTED.load(Ordering::SeqCst) == 400 && above(&root, "target") == Some(100.0)
        });
        STEP.store(2, Ordering::SeqCst);
        until("the focus scroll", || REPORTED.load(Ordering::SeqCst) < 400);
        STEP.store(3, Ordering::SeqCst);
        for _ in 0..60 {
            pump();
        }
        let start = -above(&root, "target").expect("the target");
        assert!(
            (0.0..=76.0).contains(&start),
            "the focused target is {start} points down a view of 100"
        );

        app.stop();
        window.close();
        println!("scroll_range: ok");
    }
}
