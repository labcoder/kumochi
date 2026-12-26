//! The screen watch's Mac sources: what may have changed the screen since a release. Which bit an
//! event sets is the shared rule's (`platform/screen_watch/rule.rs`); this module reads what
//! macOS tells and hands it over.
//!
//! Keys come from the hold's own event tap, which hands each event it decodes to [`heard`]:
//! there is no second tap, and no watch starts unless that one can hear what is typed. The rest
//! is attached at `start` and dropped at `stop`: one global monitor of other apps' mouse presses
//! and scrolls, never a move; the workspace's notices of an app coming to the front, the Space
//! changing and the screens going to sleep; and the displays changing. The Mac going to sleep and
//! the session resigning reach the rule through the tap, which resets on both. None asks for a
//! permission, and nothing runs on a timer. All of it is heard on the main thread. A notice or
//! an event that comes after its watch stopped does nothing.

use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventMask, NSEventType, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceScreensDidSleepNotification,
};

use super::desktop::{DisplayWatch, Observer};
use super::{foreground, keys};
use crate::input::{Event, PhysicalKey, TalkHeld};
use crate::platform::screen_watch::rule::{Read, UI, arm, disarm};
use crate::platform::screen_watch::{Changed, MouseTriggers, Sources, Unstarted, Wake};

/// What the global monitor hears: a mouse button going down or the wheel turning in another
/// app's window. A move, a drag and a button coming up aren't in it.
const PRESSES: NSEventMask = NSEventMask(
    NSEventMask::LeftMouseDown.0
        | NSEventMask::RightMouseDown.0
        | NSEventMask::OtherMouseDown.0
        | NSEventMask::ScrollWheel.0,
);

/// What a source heard, reduced to what the watch needs: never which button, where the pointer
/// was or which app it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A mouse button went down in another app's window.
    Press,
    /// The wheel turned over another app's window, the Space changed, the screens went to sleep
    /// or the displays changed.
    Changed,
    /// An app came to the front: its process, or 0 when none can be named.
    Front(u32),
}

/// Where one watch's sources report. The sources hold it weakly and the watch drops it as it
/// stops, so a source that reports later reaches nothing.
type Report = dyn Fn(Heard);

/// What `start` asks of the Mac, so tests can script what attaches and report by hand.
pub trait Native {
    /// Every source of one watch. Dropping it detaches them all.
    type Attached;

    /// Whether the event tap hears what is typed now.
    fn keys(&self) -> bool;

    /// The process of the app in front now; 0 when none can be named.
    fn front(&self) -> u32;

    /// Attaches every source to `route`, or none of them.
    fn attach(&mut self, route: Weak<dyn Fn(Heard)>) -> Option<Self::Attached>;
}

/// The real thing.
#[derive(Debug)]
pub struct AppKit;

/// One watch's monitor, notices and display watch, each removed as it drops.
pub struct Attached {
    _monitor: Monitor,
    _notices: [Observer; 3],
    _displays: DisplayWatch,
}

/// The global monitor, removed as it drops.
struct Monitor(Retained<AnyObject>);

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: the monitor this watch added, removed once.
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}

impl Native for AppKit {
    type Attached = Attached;

    fn keys(&self) -> bool {
        keys::hears()
    }

    fn front(&self) -> u32 {
        foreground::frontmost()
    }

    fn attach(&mut self, route: Weak<Report>) -> Option<Attached> {
        let mtm = MainThreadMarker::new()?;
        let pressed = Weak::clone(&route);
        let press = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: the monitor hands the block its own event, alive for the call.
            let wheel = unsafe { event.as_ref() }.r#type() == NSEventType::ScrollWheel;
            tell(&pressed, if wheel { Heard::Changed } else { Heard::Press });
        });
        // A monitor of other apps' mouse events needs no permission; one of their keys would.
        let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(PRESSES, &press)?;
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: constants AppKit exports.
        let [front, space, screens] = unsafe {
            [
                NSWorkspaceDidActivateApplicationNotification,
                NSWorkspaceActiveSpaceDidChangeNotification,
                NSWorkspaceScreensDidSleepNotification,
            ]
        };
        let fronted = Weak::clone(&route);
        // What is in front now is read, never the notice's own app, which may since have gone.
        let front = Observer::new(
            &center,
            front,
            move |_| tell(&fronted, Heard::Front(foreground::frontmost())),
            mtm,
        );
        let changed = |name| {
            let route = Weak::clone(&route);
            Observer::new(&center, name, move |_| tell(&route, Heard::Changed), mtm)
        };
        // Will-sleep and the session resigning are the tap's, which resets the rule on both.
        let notices = [front, changed(space), changed(screens)];
        let displays = DisplayWatch::new(move || tell(&route, Heard::Changed), mtm);
        Some(Attached {
            _monitor: Monitor(monitor),
            _notices: notices,
            _displays: displays,
        })
    }
}

/// Reports `heard` to the watch `route` was attached for, while that watch runs.
fn tell(route: &Weak<Report>, heard: Heard) {
    if let Some(route) = route.upgrade() {
        route(heard);
    }
}

/// The screen watch's sources. The presenter's relay starts and stops them on the main thread.
/// Nothing is attached between watches.
pub struct ScreenSources<N: Native = AppKit> {
    native: N,
    wake: Wake,
    triggers: MouseTriggers,
    /// The running watch: where its sources report, and the sources.
    watch: Option<(Rc<Report>, N::Attached)>,
}

impl ScreenSources {
    /// Sources that wake the UI through `wake`, with `triggers` saying what a mouse press does.
    pub fn with_triggers(wake: Wake, triggers: MouseTriggers) -> Self {
        Self::over(AppKit, wake, triggers)
    }
}

impl<N: Native> std::fmt::Debug for ScreenSources<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenSources")
            .field("listening", &self.watch.is_some())
            .finish_non_exhaustive()
    }
}

impl<N: Native> ScreenSources<N> {
    fn over(native: N, wake: Wake, triggers: MouseTriggers) -> Self {
        Self {
            native,
            wake,
            triggers,
            watch: None,
        }
    }
}

impl<N: Native> Sources for ScreenSources<N> {
    /// Never `Gone`: secure input passes, and keys lost for good are the pump's to fail. The
    /// release's held keys are left out: the tap decodes no repeat, so none needs an exemption,
    /// and a key that came up since the release was heard by no watch.
    fn start(&mut self, changed: Changed, _held: TalkHeld) -> Result<(), Unstarted> {
        self.stop();
        // A quiet keyboard says nothing unless the tap hears it: a panel of ours hands the keys
        // back to the app behind it with no notice.
        if !self.native.keys() {
            return Err(Unstarted::NotNow);
        }
        let (bit, wake, triggers) = (changed.clone(), Arc::clone(&self.wake), self.triggers);
        let route: Rc<Report> = Rc::new(move |heard| {
            let set = match (heard, triggers) {
                (Heard::Front(process), _) => return front(process, Read::Notice),
                (Heard::Press, MouseTriggers::KeepShownMarksOnClick) => bit.set_click(),
                (Heard::Press, MouseTriggers::ButtonsAndWheel) | (Heard::Changed, _) => bit.set(),
            };
            if set {
                wake();
            }
        });
        let attached = self
            .native
            .attach(Rc::downgrade(&route))
            .ok_or(Unstarted::NotNow)?;
        self.watch = Some((route, attached));
        arm(changed, Arc::clone(&self.wake), TalkHeld::default());
        front(self.native.front(), Read::Seed);
        Ok(())
    }

    fn stop(&mut self) {
        if self.watch.take().is_some() {
            disarm();
        }
    }
}

impl<N: Native> Drop for ScreenSources<N> {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A key event the tap decoded, with the key it is of when the event doesn't carry it, before
/// the hold's delivery. It reaches only the watch armed on the calling thread; on any other
/// thread it does nothing.
pub(super) fn heard(event: Event, key: Option<PhysicalKey>) {
    // A tap dropped as the thread's locals are torn down may find this one gone: nothing hears.
    UI.try_with(|ui| ui.borrow_mut().key(event, key, foreign))
        .ok();
}

/// `process`'s app is in front, at the watch's start or at a notice.
fn front(process: u32, read: Read) {
    UI.try_with(|ui| ui.borrow_mut().front(process, read)).ok();
}

/// Whether what is typed now goes to another app: none of Kumochi's windows is key. Off the main
/// thread nothing can say, which counts as another's.
fn foreign() -> bool {
    MainThreadMarker::new()
        .is_none_or(|mtm| NSApplication::sharedApplication(mtm).keyWindow().is_none())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use async_channel::Receiver;

    use super::*;
    use crate::input::{Edge, Key};
    use crate::platform::screen_watch::rule::tests::{heard_for_test, wake};

    /// A Mac that attaches when told to, counts what is attached and keeps each watch's route.
    #[derive(Default)]
    struct Fake {
        deaf: Cell<bool>,
        refuses: Cell<bool>,
        attached: Rc<Cell<u32>>,
        routes: RefCell<Vec<Weak<Report>>>,
    }

    struct Kept(Rc<Cell<u32>>);

    impl Drop for Kept {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    impl Native for &Fake {
        type Attached = Kept;

        fn keys(&self) -> bool {
            !self.deaf.get()
        }

        fn front(&self) -> u32 {
            EDITOR
        }

        fn attach(&mut self, route: Weak<Report>) -> Option<Kept> {
            if self.refuses.get() {
                return None;
            }
            self.routes.borrow_mut().push(route);
            self.attached.set(self.attached.get() + 1);
            Some(Kept(Rc::clone(&self.attached)))
        }
    }

    /// The app every watch here begins over, and another one. Neither is this test's process.
    const EDITOR: u32 = u32::MAX - 1;
    const BROWSER: u32 = u32::MAX - 2;

    fn sources(mac: &Fake, triggers: MouseTriggers) -> (ScreenSources<&Fake>, Receiver<()>) {
        let (wake, wakes) = wake();
        (ScreenSources::over(mac, wake, triggers), wakes)
    }

    /// A key going down in another app's window, as the tap hands it over.
    fn key_down() {
        heard_for_test(Event::Key {
            key: Key::Other(PhysicalKey::new(0x1E).expect("a key")),
            edge: Edge::Down,
        });
    }

    #[test]
    fn each_source_sets_its_own_bit_and_wakes_once() {
        let mac = Fake::default();
        let (mut sources, wakes) = sources(&mac, MouseTriggers::KeepShownMarksOnClick);
        let bit = Changed::default();
        assert_eq!(sources.start(bit.clone(), TalkHeld::default()), Ok(()));
        let route = Weak::clone(&mac.routes.borrow()[0]);
        assert_eq!(
            (mac.attached.get(), bit.is_set()),
            (1, false),
            "the seed sets nothing"
        );

        tell(&route, Heard::Press);
        tell(&route, Heard::Press);
        assert_eq!(wakes.len(), 1, "one wake for the presses");
        assert!(
            bit.take_click() && !bit.is_set(),
            "a press keeps shown marks"
        );

        tell(&route, Heard::Front(EDITOR));
        assert!(bit.take_click(), "the app the watch began over, again");
        tell(&route, Heard::Front(BROWSER));
        assert!(bit.take_foreground() && !bit.is_set());

        tell(&route, Heard::Changed);
        tell(&route, Heard::Changed);
        assert!(bit.take() && !bit.is_set());
        key_down();
        assert!(bit.take(), "the tap's keys reach the same watch");
        assert_eq!(wakes.len(), 5, "one wake each time a bit is set");

        // Where a press clears shown marks too, it is a change like any other.
        sources.stop();
        let (mut sources, wakes) = self::sources(&mac, MouseTriggers::ButtonsAndWheel);
        let bit = Changed::default();
        assert_eq!(sources.start(bit.clone(), TalkHeld::default()), Ok(()));
        tell(&mac.routes.borrow()[1], Heard::Press);
        assert_eq!((bit.take(), bit.is_set(), wakes.len()), (true, false, 1));
    }

    /// A talk key the release still had down may come up before the watch starts, where nothing
    /// hears it, so its next press is a fresh one. Mutation: arm the rule with the release's keys.
    #[test]
    fn a_key_the_release_still_held_is_a_fresh_press_once_the_watch_starts() {
        let mac = Fake::default();
        let (mut sources, wakes) = sources(&mac, MouseTriggers::KeepShownMarksOnClick);
        let bit = Changed::default();
        let f6 = PhysicalKey::new(0x40);
        let held = TalkHeld([f6, None, None, None]);
        assert_eq!(sources.start(bit.clone(), held), Ok(()));
        heard_for_test(Event::Key {
            key: Key::Other(f6.expect("a key")),
            edge: Edge::Down,
        });
        assert_eq!((bit.take(), wakes.len()), (true, 1));
    }

    /// Mutation: arm the rule before the tap is asked, or before every source is attached.
    #[test]
    fn a_watch_with_a_deaf_tap_or_a_source_that_cannot_attach_does_not_start() {
        let mac = Fake::default();
        let (mut sources, wakes) = sources(&mac, MouseTriggers::KeepShownMarksOnClick);
        for (deaf, refuses) in [(true, false), (false, true)] {
            mac.deaf.set(deaf);
            mac.refuses.set(refuses);
            let bit = Changed::default();
            assert_eq!(
                sources.start(bit.clone(), TalkHeld::default()),
                Err(Unstarted::NotNow)
            );
            key_down();
            assert_eq!(
                (mac.attached.get(), bit.is_set(), wakes.len()),
                (0, false, 0),
                "nothing is attached and nothing is armed"
            );
        }
        mac.refuses.set(false);
        assert_eq!(
            sources.start(Changed::default(), TalkHeld::default()),
            Ok(()),
            "the next release tries again"
        );
    }

    /// Mutation: keep the route alive after `stop`, or leave the rule armed.
    #[test]
    fn a_stopped_watch_is_detached_whole_and_its_late_reports_reach_nothing() {
        let mac = Fake::default();
        let (mut sources, wakes) = sources(&mac, MouseTriggers::KeepShownMarksOnClick);
        let old = Changed::default();
        assert_eq!(sources.start(old.clone(), TalkHeld::default()), Ok(()));
        sources.stop();
        assert_eq!(mac.attached.get(), 0, "every source is detached");
        key_down();
        assert!(!old.is_set(), "the rule is disarmed");

        let new = Changed::default();
        assert_eq!(sources.start(new.clone(), TalkHeld::default()), Ok(()));
        let stale = Weak::clone(&mac.routes.borrow()[0]);
        for heard in [Heard::Press, Heard::Changed, Heard::Front(BROWSER)] {
            tell(&stale, heard);
        }
        assert_eq!(
            (old.is_set(), new.is_set(), wakes.len()),
            (false, false, 0),
            "a report from the watch before sets neither bit"
        );

        // A start over a watch still running replaces it whole, and dropping the sources stops.
        assert_eq!(
            sources.start(Changed::default(), TalkHeld::default()),
            Ok(())
        );
        assert_eq!(mac.attached.get(), 1);
        drop(sources);
        assert_eq!(mac.attached.get(), 0);
        key_down();
        assert_eq!(wakes.len(), 0, "dropped sources leave the rule disarmed");
    }

    /// Mutation: add a move or a drag to the monitor's mask.
    #[test]
    fn the_monitor_hears_presses_and_scrolls_and_never_a_move() {
        let moves = NSEventMask::MouseMoved.0
            | NSEventMask::LeftMouseDragged.0
            | NSEventMask::RightMouseDragged.0
            | NSEventMask::OtherMouseDragged.0
            | NSEventMask::LeftMouseUp.0
            | NSEventMask::KeyDown.0;
        assert_eq!(PRESSES.0 & moves, 0);
        for heard in [
            NSEventMask::ScrollWheel,
            NSEventMask::LeftMouseDown,
            NSEventMask::RightMouseDown,
            NSEventMask::OtherMouseDown,
        ] {
            assert_ne!(PRESSES.0 & heard.0, 0);
        }
    }
}
