//! The screen watch's Windows sources: what may have changed the screen since a hold's
//! release. Each sets one of the watch's bits and wakes the UI for it: from this thread's half
//! only when it sets a bit that was clear, and at most once per trigger class (one in GPUI, or
//! one click and one wheel under `KeepShownMarksOnClick`) from the mouse thread for each arm.
//! Which bit an event sets is the shared rule's (`platform/screen_watch/rule.rs`); this module
//! reads what Windows knows and hands it over.
//!
//! Keys, the window in front, the session and the display are heard on the UI thread: by the
//! proxy's keyboard and message arms, which call in here, and by one foreground hook. The mouse
//! is heard on a thread of its own (`sources.rs`), so a mouse that reports thousands of
//! times a second puts nothing on the UI's queue. Only the bit and a wake with nothing in it
//! cross between the two.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::presence::focus::{self, process_of};
use crate::input::{Event, PhysicalKey};
use crate::platform::screen_watch::Wake;
use crate::platform::screen_watch::rule::{Read, UI, arm, disarm};

mod sources;

pub use sources::ScreenSources;

thread_local! {
    /// Reads the process in front now; tests put a scripted one here.
    static FRONT: Cell<fn() -> u32> = const { Cell::new(front_process) };
}

/// A keyboard or lifecycle event the proxy heard, already reduced by the keyboard adapter. It
/// reaches only the watch armed on the calling thread; on any other thread it does nothing.
pub fn heard(event: Event, modifier: Option<PhysicalKey>, dismiss_escape: Option<u64>) {
    if event == Event::Escape && dismiss_escape.is_some() {
        return;
    }
    // A proxy disarmed as the thread's locals are torn down may find this one gone: nothing hears.
    UI.try_with(|ui| {
        ui.borrow_mut().key(event, modifier, || {
            // SAFETY: a plain query with no arguments.
            let front = unsafe { GetForegroundWindow() };
            foreign(front)
        });
    })
    .ok();
}

/// The foreground hook's notice: another window may have come to the front. What is in front
/// now is read, never the notice's own window, which may since have closed or been recycled.
/// Like [`heard`], it acts on the calling thread's watch.
pub(super) fn foreground() {
    front(Read::Notice);
}

/// The shell's activation message, from the watch's own listener or the one a shell runs for its
/// whole life. What is in front now is read, as for a notice. Like [`heard`], it acts on the
/// calling thread's watch.
// shortcut: read once, as the message arrives, when the new window was already in front in 18 of
// 18 switches measured; read again later if marks are seen to stay after a switch.
pub fn activated() {
    front(Read::Activated);
}

/// A watch was just armed: the app in front now is the one its picture and marks are over.
pub(super) fn seed() {
    front(Read::Seed);
}

fn front(read: Read) {
    let process = FRONT.get()();
    UI.try_with(|ui| ui.borrow_mut().front(process, read)).ok();
}

/// The process of the window in front now; 0 when none can be named.
fn front_process() -> u32 {
    process_of(focus::foreground())
}

/// Whether `window` is another process's. One that can't be named counts as another's.
fn foreign(window: HWND) -> bool {
    // SAFETY: a plain query with no arguments.
    window.is_invalid() || process_of(window) != unsafe { GetCurrentProcessId() }
}

#[cfg(test)]
mod tests {
    use crate::input::{Event, TalkHeld};
    use crate::platform::screen_watch::rule::disarm;
    use crate::platform::screen_watch::rule::tests::watch;
    pub(super) use crate::platform::screen_watch::rule::tests::{heard_for_test, wake};

    #[test]
    fn the_picker_takes_only_its_escape_before_the_watch() {
        let (bit, wakes) = watch(TalkHeld::default());
        super::heard(Event::Escape, None, Some(7));
        assert_eq!((bit.is_set(), wakes.len()), (false, 0));
        super::heard(Event::Escape, None, None);
        assert_eq!((bit.is_set(), wakes.len()), (true, 1));
        super::heard(Event::Escape, None, Some(7));
        assert_eq!((bit.is_set(), wakes.len()), (true, 1));
        disarm();
    }
}
