//! An opt-in check that the dock's full-screen watch follows another app's real window, on
//! `AppKit`'s main thread. The other app is this same program: it zooms a window, then takes it full
//! screen and back. The watching app then does the same, which counts as nothing.

fn main() {
    #[cfg(target_os = "macos")]
    match std::env::args().nth(1).as_deref() {
        Some("--appkit") => mac::watch(),
        Some("--window") => mac::other(),
        _ => {}
    }
}

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "opens a window of its own")]
mod mac {
    use std::cell::RefCell;
    use std::process::Command;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use kumochi_shell_core::platform::macos::full_screen::FullScreenWatch;
    use kumochi_shell_core::presence::wanted::Primary;
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSWindow,
        NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSSize, ns_string};

    /// How long the window stays as it is after each change, in seconds.
    const STAY: f64 = 4.0;

    fn app(policy: NSApplicationActivationPolicy) -> (Retained<NSApplication>, MainThreadMarker) {
        let mtm = MainThreadMarker::new().expect("the check runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        assert!(app.setActivationPolicy(policy), "the policy is refused");
        app.finishLaunching();
        (app, mtm)
    }

    fn run(app: &NSApplication, seconds: f64) {
        let end = NSDate::dateWithTimeIntervalSinceNow(seconds);
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&end),
            ns_string!("kCFRunLoopDefaultMode"),
            true,
        ) {
            app.sendEvent(&event);
        }
    }

    pub(super) fn other() {
        let (app, mtm) = app(NSApplicationActivationPolicy::Regular);
        window(&app, mtm);
    }

    fn window(app: &NSApplication, mtm: MainThreadMarker) {
        // SAFETY: a plain window made on the main thread and never closed.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(480.0, 320.0)),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
        window.makeKeyAndOrderFront(None);
        run(app, 1.0);
        window.zoom(None);
        run(app, STAY);
        window.toggleFullScreen(None);
        run(app, STAY);
        assert!(
            window.styleMask().contains(NSWindowStyleMask::FullScreen) && window.isOnActiveSpace(),
            "the window isn't shown full screen"
        );
        window.toggleFullScreen(None);
        run(app, STAY);
    }

    pub(super) fn watch() {
        let (app, mtm) = app(NSApplicationActivationPolicy::Accessory);
        let watched = || {
            let told = Rc::new(RefCell::new(Vec::new()));
            let heard = Rc::clone(&told);
            let watch = FullScreenWatch::new(move |primary| heard.borrow_mut().push(primary), mtm);
            (told, watch)
        };
        let until = |told: &RefCell<Vec<Primary>>, primary: Primary| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while told.borrow().last() != Some(&primary) {
                assert!(Instant::now() < deadline, "never told {primary:?}");
                run(&app, 0.05);
            }
        };
        let (told, _watch) = watched();
        assert_eq!(*told.borrow(), [Primary::Clear], "told at the start");
        let started = Instant::now();
        #[expect(clippy::disallowed_methods, reason = "this process starts no other")]
        let mut other = Command::new(std::env::current_exe().expect("this program"))
            .arg("--window")
            .spawn()
            .expect("the other app");
        until(&told, Primary::Fullscreen);
        assert!(
            started.elapsed() > Duration::from_secs_f64(STAY),
            "a zoomed window isn't full screen"
        );
        let (late, _second) = watched();
        until(&late, Primary::Fullscreen);
        until(&told, Primary::Clear);
        assert!(
            other.wait().expect("the other app ends").success(),
            "the other app failed"
        );
        told.borrow_mut().clear();
        window(&app, mtm);
        let told = told.borrow();
        assert!(
            !told.is_empty() && told.iter().all(|primary| *primary == Primary::Clear),
            "this app's own full screen counts: {told:?}"
        );
    }
}
