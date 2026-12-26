//! Other apps' windows on the Mac, as the system's window list gives them without a permission:
//! each window's number, owner's process, layer, bounds and on-screen flag. Never a title, an
//! owner's name from the list, or pixels; the only name read is the app's own, as the system
//! shows it in the Dock, for the drop label. The list has no notices, so a watch looks at its one
//! window on a timer while it lives, slowly while the window is still, and nothing runs when no
//! watch does. Its monitor hears that a mouse button went down, never where or a key. The rules are in
//! `platform/mac_host.rs`; how it fits: docs/development/kumo.md, "The carry".

use std::cell::RefCell;
use std::fmt;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Instant;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplicationDidUnhideNotification, NSEvent, NSEventMask, NSRunningApplication, NSScreen,
    NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowIsOnscreen,
    kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_foundation::{NSDate, NSNotificationCenter, NSTimer};

use super::desktop::{DisplayWatch, Observer, screens};
use crate::platform::host::{HostChange, HostFacts, HostId, Label, Reading, WatchError, WatchGen};
use crate::platform::mac_host::{
    Follow, Listed, Mouse, REST, Shown, facts, front, ours_above, points, shown, under,
};
use crate::presence::desktop::Desktop;

/// Looks a second while a window may be changing, on a screen that doesn't say its own rate.
const FRAMES: isize = 60;

type Entry = CFDictionary<CFString, CFType>;

/// The frontmost ordinary window of another app under `point`, in the Mac dock's units
/// (`mac_host::points`), as its facts are. None off the main thread, on a desktop whose primary
/// doesn't map, or over nothing.
pub(crate) fn host_at(point: [i32; 2]) -> Option<HostFacts> {
    let mtm = MainThreadMarker::new()?;
    let desktop = Desktop::map(&screens().ok()?).ok()?;
    let own = i32::try_from(std::process::id()).ok()?;
    seen(
        &under(&on_screen(), own, points(&desktop, point))?,
        &desktop,
        mtm,
    )
}

/// The frontmost ordinary window of another app, by its number alone, which a release reads
/// twice: macOS tells nobody when another window of the app in front comes forward by itself. 0
/// while no other app has one on screen. None when the list can't be read whole: the menu bar and
/// the Dock are always in it, so an empty one says nothing, and an entry that can't be read may
/// be the window in front. Quartz, any thread.
#[must_use]
pub fn front_window() -> Option<u32> {
    let own = i32::try_from(std::process::id()).ok()?;
    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    let count = list.len();
    front(&listed(list), count, own)
}

/// Window `id` read again, while it's listed and still its process's. It's `Covered` while
/// nothing of him should show on it: listed but off screen, which is a window on another Space
/// as far as a read alone can tell, or with its title bar on no display, as while its Space
/// slides away. None once it's unlisted or too small to hold a title bar, which is its own
/// size and not something in its way, or on a desktop that doesn't map.
// shortcut: a window number the system gave to a later window of the same process reads as that
// window; numbers aren't reused soon, and the watch tells a number that went unlisted as gone.
pub(crate) fn read(id: HostId) -> Option<Reading> {
    let mtm = MainThreadMarker::new()?;
    let window = one(id)?;
    let desktop = Desktop::map(&screens().ok()?).ok()?;
    Some(match shown(&window, &desktop, &visible(mtm))? {
        Shown::Seen(caption) => Reading::Seen(HostFacts {
            id,
            caption,
            label: label(window.owner),
        }),
        Shown::Covered => Reading::Covered,
    })
}

/// Looks at host `id` and tells `heard` what changed, tagged `w`, until dropped: its bounds,
/// whether it's on screen, and which window of ours is the nearest in front of it. It looks every
/// [`REST`] while nothing changes, and at the main screen's rate while a mouse button is
/// down and for half a second after a press, a new front app, a Space change or a change told.
/// A change of the displays is told as a move too, since the facts read of the same bounds
/// change with them. A change of size with no button down is the system animating the window,
/// and is told once it settles. Fails closed off the main thread or when the window isn't
/// listed now.
// shortcut: a window moved or raised by the keyboard or another app is seen up to `REST` late,
// and a dragged one trails by a frame; a notice per move needs Accessibility.
pub(crate) fn watch_host(
    id: HostId,
    w: WatchGen,
    heard: impl Fn(WatchGen, HostChange) + 'static,
) -> Result<HostWatch, WatchError> {
    let mtm = MainThreadMarker::new().ok_or(WatchError)?;
    let (first, over) = looked(id).ok_or(WatchError)?;
    let follow = Rc::new(RefCell::new(Follow::new(&first, over, Instant::now())));
    let frames = NSScreen::mainScreen(mtm).map_or(FRAMES, |screen| screen.maximumFramesPerSecond());
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "a frame rate is a small whole number"
    )]
    let frame = 1.0 / frames.max(1) as f64;
    let heard = Rc::new(heard);
    let (looking, telling) = (Rc::clone(&follow), Rc::clone(&heard));
    let tick = RcBlock::new(move |timer: NonNull<NSTimer>| {
        let now = Instant::now();
        // The borrow ends before the listener runs, so it may drop this watch.
        let (seen, over) = looked(id).unzip();
        let mouse = if NSEvent::pressedMouseButtons() == 0 {
            Mouse::Up
        } else {
            Mouse::Down
        };
        let told = looking
            .borrow_mut()
            .poll(seen.as_ref(), over.flatten(), mouse, now);
        if mouse == Mouse::Down || looking.borrow().lively(now) {
            // SAFETY: the run loop hands the block its own live timer.
            let timer = unsafe { timer.as_ref() };
            timer.setFireDate(&NSDate::dateWithTimeIntervalSinceNow(frame));
        }
        if let Some(change) = told {
            telling(w, change);
        }
    });
    // SAFETY: the block runs on this run loop, the main thread's, where `mtm` proves it was
    // made, so it needn't be sendable.
    let timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(REST.as_secs_f64(), true, &tick)
    };
    let stir = {
        let (follow, timer) = (Rc::clone(&follow), timer.clone());
        Rc::new(move |space: bool| {
            let now = Instant::now();
            if space {
                follow.borrow_mut().space_changed(now);
            } else {
                follow.borrow_mut().stir(now);
            }
            timer.setFireDate(&NSDate::now());
        })
    };
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: a constant AppKit exports.
    let space = unsafe { NSWorkspaceActiveSpaceDidChangeNotification };
    // SAFETY: a constant AppKit exports.
    let front = unsafe { NSWorkspaceDidActivateApplicationNotification };
    let [spaced, fronted, pressed] = [(); 3].map(|()| Rc::clone(&stir));
    let press = RcBlock::new(move |_: NonNull<NSEvent>| pressed(false));
    // A monitor of other apps' mouse presses needs no permission; one of keys would. Without it
    // the watch still works, a `REST` late.
    let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown,
        &press,
    );
    let displays = {
        let (follow, timer) = (Rc::clone(&follow), timer.clone());
        Rc::new(move || {
            let told = follow.borrow_mut().displays_changed(Instant::now());
            timer.setFireDate(&NSDate::now());
            if let Some(change) = told {
                // Held here, so a listener that drops this watch doesn't free itself.
                let heard = Rc::clone(&heard);
                heard(w, change);
            }
        })
    };
    let back = Rc::clone(&displays);
    // SAFETY: a constant AppKit exports.
    let unhidden = unsafe { NSApplicationDidUnhideNotification };
    let notices = [
        Observer::new(&center, space, move |_| spaced(true), mtm),
        Observer::new(&center, front, move |_| fronted(false), mtm),
        Observer::new(
            &NSNotificationCenter::defaultCenter(),
            unhidden,
            move |_| back(),
            mtm,
        ),
    ];
    let displays = DisplayWatch::new(move || displays(), mtm);
    Ok(HostWatch {
        timer,
        monitor,
        _notices: notices,
        _displays: displays,
    })
}

/// A running watch; dropping it stops the timer, the press monitor and every notice.
pub struct HostWatch {
    timer: Retained<NSTimer>,
    monitor: Option<Retained<AnyObject>>,
    _notices: [Observer; 3],
    _displays: DisplayWatch,
}

impl fmt::Debug for HostWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostWatch").finish_non_exhaustive()
    }
}

impl Drop for HostWatch {
    fn drop(&mut self) {
        self.timer.invalidate();
        if let Some(monitor) = self.monitor.take() {
            // SAFETY: the monitor is the one this watch added, removed once.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// The facts and label of a listed window.
fn seen(window: &Listed, desktop: &Desktop, mtm: MainThreadMarker) -> Option<HostFacts> {
    Some(HostFacts {
        id: HostId {
            window: usize::try_from(window.number).ok()?,
            process: u32::try_from(window.owner).ok()?,
            thread: 0,
        },
        caption: facts(window.bounds, desktop, &visible(mtm))?,
        label: label(window.owner),
    })
}

/// Every screen's visible frame, in `AppKit`'s bottom-left points.
fn visible(mtm: MainThreadMarker) -> Vec<[f64; 4]> {
    let screens = NSScreen::screens(mtm);
    (0..screens.count())
        .map(|index| {
            let frame = screens.objectAtIndex(index).visibleFrame();
            [
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ]
        })
        .collect()
}

/// The app's name as the system shows it, if it has one.
fn name_of(process: i32) -> Option<String> {
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(process)?;
    Some(app.localizedName()?.to_string())
}

/// That name for the drop label; empty when it has none.
fn label(process: i32) -> Label {
    let name = name_of(process).unwrap_or_default();
    Label::new(&name.encode_utf16().collect::<Vec<_>>())
}

/// The name of the app whose window is `id`, if the window is still that app's once it's read.
pub(crate) fn app_name(id: HostId) -> Option<String> {
    let name = name_of(i32::try_from(id.process).ok()?)?;
    one(id).map(|_| name)
}

/// One look for a watch: window `id`'s entry, and the nearest window of ours in front of it
/// while it's on screen. One read of the on-screen list answers both; off screen, the window is
/// read alone.
pub(super) fn looked(id: HostId) -> Option<(Listed, Option<u32>)> {
    let own = i32::try_from(std::process::id()).ok()?;
    let list = on_screen();
    match entry(&list, id) {
        Some(window) => Some((window, ours_above(&list, window.number, own))),
        None => one(id).map(|window| (window, None)),
    }
}

/// Window `id`'s entry in `list`, while it's ordinary and still its process's.
pub(super) fn entry(list: &[Listed], id: HostId) -> Option<Listed> {
    let number = u32::try_from(id.window).ok()?;
    let owner = i32::try_from(id.process).ok()?;
    list.iter()
        .copied()
        .find(|window| window.number == number && window.owner == owner && window.layer == 0)
}

/// The windows on screen now, front to back.
pub(super) fn on_screen() -> Vec<Listed> {
    CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )
    .map_or_default(listed)
}

/// Window `id`'s entry, on screen or not.
fn one(id: HostId) -> Option<Listed> {
    let number = u32::try_from(id.window).ok()?;
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, number)?;
    entry(&listed(list), id)
}

/// The list's windows in its order, front to back. An entry missing a field is skipped.
fn listed(list: CFRetained<CFArray>) -> Vec<Listed> {
    // SAFETY: the window list is an array of dictionaries keyed by strings.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<Entry>>(list) };
    (0..list.len())
        .filter_map(|index| list.get(index))
        .filter_map(|entry| window_of(|key| entry.get(key)))
        .collect()
}

/// The window an entry describes, reading five of its fields through `field` and no other.
fn window_of(field: impl Fn(&CFString) -> Option<CFRetained<CFType>>) -> Option<Listed> {
    // SAFETY: a constant string Quartz exports.
    let number = unsafe { kCGWindowNumber };
    // SAFETY: a constant string Quartz exports.
    let owner = unsafe { kCGWindowOwnerPID };
    // SAFETY: a constant string Quartz exports.
    let layer = unsafe { kCGWindowLayer };
    // SAFETY: a constant string Quartz exports.
    let bounds = unsafe { kCGWindowBounds };
    // SAFETY: a constant string Quartz exports.
    let on_screen = unsafe { kCGWindowIsOnscreen };
    let number_at = |key: &CFString| field(key)?.downcast::<CFNumber>().ok();
    Some(Listed {
        number: u32::try_from(number_at(number)?.as_i64()?).ok()?,
        owner: number_at(owner)?.as_i32()?,
        layer: number_at(layer)?.as_i32()?,
        bounds: area(field(bounds)?.downcast::<CFDictionary>().ok()?)?,
        on_screen: field(on_screen)
            .and_then(|flag| flag.downcast::<CFBoolean>().ok())
            .is_some_and(|flag| flag.as_bool()),
    })
}

/// A window's bounds, in desktop points with y growing down.
fn area(bounds: CFRetained<CFDictionary>) -> Option<[f64; 4]> {
    // SAFETY: a window's bounds are a dictionary of numbers keyed by strings.
    let bounds = unsafe { CFRetained::cast_unchecked::<Entry>(bounds) };
    let side = |name: &'static str| {
        bounds
            .get(&CFString::from_static_str(name))?
            .downcast::<CFNumber>()
            .ok()?
            .as_f64()
    };
    Some([side("X")?, side("Y")?, side("Width")?, side("Height")?])
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// An entry is asked for its number, owner, layer, bounds and on-screen flag, and for
    /// nothing else: never its title or its owner's name. Mutation: read `kCGWindowName`.
    #[test]
    fn an_entry_is_asked_for_five_fields_and_never_a_name() {
        let keys = RefCell::new(Vec::new());
        let window = window_of(|key| {
            keys.borrow_mut().push(key.to_string());
            let size = CFDictionary::<CFString, CFType>::from_slices(
                &[
                    &*CFString::from_static_str("X"),
                    &*CFString::from_static_str("Y"),
                    &*CFString::from_static_str("Width"),
                    &*CFString::from_static_str("Height"),
                ],
                &[
                    &**CFNumber::new_f64(10.0),
                    &**CFNumber::new_f64(20.0),
                    &**CFNumber::new_f64(300.0),
                    &**CFNumber::new_f64(200.0),
                ],
            );
            Some(match key.to_string().as_str() {
                "kCGWindowBounds" => size.as_opaque().into(),
                "kCGWindowIsOnscreen" => CFBoolean::new(true).into(),
                _ => CFNumber::new_i32(7).into(),
            })
        });
        assert_eq!(
            window,
            Some(Listed {
                number: 7,
                owner: 7,
                layer: 7,
                bounds: [10.0, 20.0, 300.0, 200.0],
                on_screen: true,
            })
        );
        assert_eq!(
            keys.into_inner(),
            [
                "kCGWindowNumber",
                "kCGWindowOwnerPID",
                "kCGWindowLayer",
                "kCGWindowBounds",
                "kCGWindowIsOnscreen"
            ]
        );
    }

    /// A window number nothing has is unlisted, so it has no entry to read or to watch.
    #[test]
    fn a_window_number_nothing_has_is_unlisted() {
        let id = HostId {
            window: usize::try_from(u32::MAX).expect("fits"),
            process: std::process::id(),
            thread: 0,
        };
        assert_eq!(one(id), None);
    }
}
