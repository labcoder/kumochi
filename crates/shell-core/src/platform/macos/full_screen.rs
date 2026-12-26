//! Whether another app is full screen on the primary display. macOS has no notice of it,
//! but it gives a full-screen app a Space of its own, so this keeps an invisible window on every
//! ordinary Space of that display and asks, as each Space change ends, whether the window is on
//! the one now shown. It asks for no permission and polls nothing.

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSStatusWindowLevel, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification,
};
use objc2_core_graphics::CGMainDisplayID;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSTimer};

use super::desktop::{DisplayWatch, Observer};
use crate::presence::wanted::Primary;

/// Runs `told` on the main thread with whether the primary display shows another app full screen:
/// once now, once more after [`SETTLED`], and as each change of Space ends or the primary display
/// changes, until the watch drops. A start under a full-screen app reads clear until that second
/// read, so the bar may show for as long.
// shortcut: an app that covers the screen and hides the menu bar with no Space of its own, as some
// games do, reads as clear; hear those once one is seen under the dock.
pub struct FullScreenWatch {
    marker: Retained<NSWindow>,
    first: Retained<NSTimer>,
    _space: Observer,
    _displays: DisplayWatch,
}

impl FullScreenWatch {
    #[must_use]
    pub fn new(told: impl Fn(Primary) + 'static, mtm: MainThreadMarker) -> Self {
        let marker = marker(mtm);
        let read = {
            let marker = marker.clone();
            Rc::new(move || {
                // Kumochi's own full-screen window covers no one else's, as on Windows.
                let own = NSApplication::sharedApplication(mtm)
                    .windows()
                    .iter()
                    .any(|window| {
                        window.styleMask().contains(NSWindowStyleMask::FullScreen)
                            && window.isOnActiveSpace()
                            && window
                                .screen()
                                .is_some_and(|screen| screen.frame().origin == CORNER)
                    });
                told(if own || marker.isOnActiveSpace() {
                    Primary::Clear
                } else {
                    Primary::Fullscreen
                });
            })
        };
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: a constant AppKit exports.
        let changed = unsafe { NSWorkspaceActiveSpaceDidChangeNotification };
        let heard = Rc::clone(&read);
        let space = Observer::new(&center, changed, move |_| heard(), mtm);
        let placed = marker.clone();
        let moved = Rc::clone(&read);
        let primary = Cell::new(CGMainDisplayID());
        let displays = DisplayWatch::new(
            move || {
                placed.setFrameOrigin(CORNER);
                // The notice also comes in the middle of a switch of Space, while neither window is on
                // the one shown, so only another primary display is read.
                // shortcut: no second read, though a new primary display may read clear at first, as
                // a new marker does; add one if the bar is seen to stay there.
                let now = CGMainDisplayID();
                if primary.replace(now) != now {
                    moved();
                }
            },
            mtm,
        );
        read();
        let again = RcBlock::new(move |_: NonNull<NSTimer>| read());
        // SAFETY: the block runs on this run loop, the main thread's, where `mtm` proves it was
        // made, so it needn't be sendable.
        let first = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(SETTLED, false, &again)
        };
        Self {
            marker,
            first,
            _space: space,
            _displays: displays,
        }
    }
}

impl Drop for FullScreenWatch {
    fn drop(&mut self) {
        self.first.invalidate();
        self.marker.orderOut(None);
    }
}

/// How long the system may take, in seconds, to say that a marker made under a full-screen app isn't
/// on its Space: until then it reads as if it were. It took 33 ms on macOS 26.5.
const SETTLED: f64 = 0.5;

/// The primary display's bottom-left corner, `AppKit`'s origin.
const CORNER: NSPoint = NSPoint::new(0.0, 0.0);

/// An invisible point on every ordinary Space of the primary display and, by `FullScreenNone`, on
/// no full-screen one: without that flag it joins those too (measured on macOS 26.5). It takes no
/// click and no focus, and sits off the ordinary layer, where a carried Kumo looks for windows
/// (`mac_host`).
fn marker(mtm: MainThreadMarker) -> Retained<NSWindow> {
    // SAFETY: a borderless window made on the main thread and kept by the watch.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(CORNER, NSSize::new(1.0, 1.0)),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenNone
            | NSWindowCollectionBehavior::Stationary,
    );
    window.setLevel(NSStatusWindowLevel);
    window.setAlphaValue(0.0);
    window.setIgnoresMouseEvents(true);
    window.setExcludedFromWindowsMenu(true);
    window.setCanHide(false);
    window.setAccessibilityElement(false);
    window.orderFrontRegardless();
    window
}
