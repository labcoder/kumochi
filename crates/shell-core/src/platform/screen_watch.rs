//! What may have changed the screen while marks point at it, as the platform reports it: one
//! bit. What sets it on the UI thread is in `screen_watch/rule.rs`, the Windows sources live in
//! `windows/screen_watch.rs`, the Mac's in `macos/screen_watch.rs`, and the rules that use the
//! bit in `presenter/watch.rs`. How it fits: docs/development/scene.md, "Screen scenes in the
//! shell".

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(any(windows, target_os = "macos"))]
pub use rule::changed;
#[cfg(any(windows, target_os = "macos"))]
#[cfg(any(test, feature = "test-support"))]
pub use rule::{arm, disarm};

#[cfg(target_os = "macos")]
pub use super::macos::screen_watch::ScreenSources;
#[cfg(windows)]
pub use super::windows::screen_watch::{ScreenSources, activated, heard};
use crate::input::TalkHeld;

// Built only where a system has sources to call it.
#[cfg(any(windows, target_os = "macos"))]
pub(in crate::platform) mod rule;

const CHANGED_BIT: u8 = 1 << 0;
const CLICKED_BIT: u8 = 1 << 1;
const FOREGROUND_BIT: u8 = 1 << 2;

/// The watch's change bits: something may have changed the screen, another app came to the
/// front, or a mouse button clicked while `NativeShell` keeps shown marks up. Which key went
/// down, where the pointer was and which app came forward never reach it.
#[derive(Clone, Debug, Default)]
pub struct Changed(Arc<AtomicU8>);

impl Changed {
    /// A source saw one of its events. True when this set the bit, so a source wakes the UI
    /// once for a change and not for every event after it. A fixed amount of work and no
    /// allocation, so an input handler may call it.
    pub fn set(&self) -> bool {
        self.set_bit(CHANGED_BIT)
    }

    /// A mouse button went down in another process's window under
    /// `MouseTriggers::KeepShownMarksOnClick`. Invalidates pending capture and expecting watches,
    /// without dismissing marks that are already shown.
    #[cfg_attr(
        not(any(windows, target_os = "macos", test)),
        expect(dead_code, reason = "called by a system's mouse source and tests")
    )]
    pub(crate) fn set_click(&self) -> bool {
        self.set_bit(CLICKED_BIT)
    }

    /// Another app than the one the watch began over came to the front. A change like
    /// [`Changed::set`]'s, kept apart only so the clear can say why.
    #[cfg_attr(
        not(any(windows, target_os = "macos", test)),
        expect(dead_code, reason = "called by the shared rule and tests")
    )]
    pub(crate) fn set_foreground(&self) -> bool {
        self.set_bit(FOREGROUND_BIT)
    }

    fn set_bit(&self, bit: u8) -> bool {
        self.0.fetch_or(bit, Ordering::AcqRel) & bit == 0
    }

    /// Whether this generation changed (or saw a click), without consuming the evidence.
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire) != 0
    }

    /// Reads the change bit and clears it without touching the others. A clear bit is only
    /// read, so the frame that finds nothing changed writes nothing.
    pub(crate) fn take(&self) -> bool {
        self.take_bit(CHANGED_BIT)
    }

    /// Reads the click bit and clears it without touching the others.
    pub(crate) fn take_click(&self) -> bool {
        self.take_bit(CLICKED_BIT)
    }

    /// Reads the foreground bit and clears it without touching the others.
    pub(crate) fn take_foreground(&self) -> bool {
        self.take_bit(FOREGROUND_BIT)
    }

    fn take_bit(&self, bit: u8) -> bool {
        self.0.load(Ordering::Acquire) & bit != 0
            && self.0.fetch_and(!bit, Ordering::AcqRel) & bit != 0
    }

    /// Clears every bit as the presenter's read does, so a source's tests can stand where the
    /// presenter has read it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn clear(&self) {
        self.take();
        self.take_click();
        self.take_foreground();
    }
}

/// What a source calls once it has set the bit, to wake the UI: on an event, never per frame.
/// The call allocates nothing; what the wake queues, and any allocation that takes, is the
/// shell's. It runs inside a source's event handler (on Windows a window procedure or a hook)
/// while the watch's state is borrowed, so it must only queue and never call back into the watch.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How mouse button clicks in another process's window affect an armed screen watch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTriggers {
    /// Mouse button presses and wheel turns dismiss both pending capture and displayed marks.
    #[default]
    ButtonsAndWheel,
    /// Mouse button clicks invalidate pending capture, while displayed marks stay up until a
    /// wheel turn, key press, foreground or display change, Esc, next hold, or timeout.
    KeepShownMarksOnClick,
}

/// Why [`Sources::start`] didn't start the sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unstarted {
    /// Not this time: a source isn't ready yet, another component holds what it needs, a stop
    /// left something behind, or the change came first. The next release tries again.
    NotNow,
    /// Not for the rest of the process: a source ended and is never started again.
    Gone,
}

/// The platform's event sources, held only while a watch listens. Between `start` and `stop`
/// each of these sets the bit, and nothing else does:
///
/// - a key going down while the foreground window belongs to another process;
/// - the wheel turning, or a mouse button going down (under
///   `MouseTriggers::KeepShownMarksOnClick`, button clicks invalidate pending capture without
///   dismissing displayed marks; never a pointer move: the user is likely moving towards the
///   thing);
/// - another app coming to the front: neither Kumochi's own windows nor a return to the app
///   the watch began over count ([`Over`](crate::app_switch::Over));
/// - the session locking, the desktop switching, or the computer suspending;
/// - the display's resolution, scaling or arrangement changing.
///
/// A source whose [`Changed::set`] set the bit wakes the UI thread, which calls
/// [`Presenter::source_woke`](crate::presenter::Presenter::source_woke). The wake carries
/// nothing and only has the bit read. Every release starts the sources again on a bit of its
/// own, so a wake still queued from the watch before, or a handler of it still running,
/// changes nothing. A source never calls
/// [`Presenter::screen_changed`](crate::presenter::Presenter::screen_changed), which sets the
/// bit for an event the shell itself knows of.
///
/// The watch guards the time after the hold's picture is taken, and the caller's order gives
/// the sources all of it. The shell starts them, through
/// [`Presenter::screen_released`](crate::presenter::Presenter::screen_released), before it
/// writes the hold's `ScreenRelease`, and the brain takes the picture only after it reads
/// that message. So the sources listen before the picture exists: an event between the start
/// and the picture sets the bit and at worst skips a mark, and one before the start is older
/// than the picture and isn't the watch's to see. No event needs a time.
pub trait Sources {
    /// Starts every source on `changed`, this watch's own bit. `held` names the talk keys
    /// still down from the hold just released: until each comes up, its repeats are the
    /// hold's and set nothing.
    ///
    /// The sources are stopped when this is called. The shell reports every recognized hold
    /// with `screen_changed` before that hold's release, which stops any that listen, and
    /// `screen_released` stops any still listening before it calls this.
    /// # Errors
    /// One couldn't start, and why; the implementation has then stopped the others, and the
    /// caller shows no marks.
    fn start(&mut self, changed: Changed, held: TalkHeld) -> Result<(), Unstarted>;

    /// Stops every source. Work of theirs that was queued or in flight, or a source's own
    /// end, can still set this watch's own bit afterwards and wake the UI for it; none of it
    /// can set a newer watch's.
    fn stop(&mut self);
}
