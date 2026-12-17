//! System Settings' windows, as the system's window list gives them without a permission: each
//! window's id, layer, bounds and on-screen flag, for System Settings' own process only. Another
//! app's entry is dropped once its owner is read, before any other field. Never a title, an owner
//! name or pixels. Also the workspace's notices that it came forward or stepped back, that the Mac
//! sleeps, that an app quit, and that Reduce Motion changed. How it fits:
//! docs/development/permissions.md.

use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceApplicationKey,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidHideApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification, NSWorkspaceDidUnhideApplicationNotification,
    NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceScreensDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowIsOnscreen,
    kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_foundation::{NSNotification, NSString};

use super::desktop::Observer;
use crate::grants::follow::Window;
use crate::grants::place::Area;

const SETTINGS: &str = "com.apple.systempreferences";

type Entry = CFDictionary<CFString, CFType>;

/// System Settings' process id, while it runs.
pub fn owner() -> Option<i32> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(SETTINGS))
        .firstObject()
        .map(|app| app.processIdentifier())
        .filter(|&pid| pid > 0)
}

/// Every window of process `owner`; none when the list is unavailable.
pub fn windows(owner: i32) -> Option<Vec<Window>> {
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::ExcludeDesktopElements, 0)?;
    Some(owned(list, owner))
}

/// Window `id`, while it's listed and `owner`'s.
pub fn window(owner: i32, id: u32) -> Option<Window> {
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    owned(list, owner)
        .into_iter()
        .find(|window| window.id == id)
}

/// Whether System Settings is the front app.
pub fn in_front() -> bool {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .is_some_and(|bundle| bundle.to_string() == SETTINGS)
}

/// Whether Reduce Motion is on.
pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// What the workspace said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The front app may have changed; `fresh` when the screen may have changed under a front
    /// app that stayed in front: a Space change or a wake.
    Front { fresh: bool },
    /// The Mac or its screens are going to sleep.
    Asleep,
    /// System Settings quit: the process that did. Another app's quit says nothing.
    Quit(i32),
    /// Reduce Motion may have changed.
    Motion,
}

/// The workspace's notices, heard on the main thread while the watch lives.
pub struct Watch(#[expect(dead_code, reason = "held for its drop")] Vec<Observer>);

/// Watches on the main thread, the observers' queue, which `mtm` proves this is.
pub fn watch(heard: impl Fn(Notice) + 'static, mtm: MainThreadMarker) -> Watch {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: a constant AppKit exports.
    let activated = unsafe { NSWorkspaceDidActivateApplicationNotification };
    // SAFETY: a constant AppKit exports.
    let hid = unsafe { NSWorkspaceDidHideApplicationNotification };
    // SAFETY: a constant AppKit exports.
    let unhid = unsafe { NSWorkspaceDidUnhideApplicationNotification };
    // SAFETY: a constant AppKit exports.
    let space = unsafe { NSWorkspaceActiveSpaceDidChangeNotification };
    // SAFETY: a constant AppKit exports.
    let woke = unsafe { NSWorkspaceDidWakeNotification };
    // SAFETY: a constant AppKit exports.
    let screens_woke = unsafe { NSWorkspaceScreensDidWakeNotification };
    // SAFETY: a constant AppKit exports.
    let sleeps = unsafe { NSWorkspaceWillSleepNotification };
    // SAFETY: a constant AppKit exports.
    let screens_sleep = unsafe { NSWorkspaceScreensDidSleepNotification };
    // SAFETY: a constant AppKit exports.
    let quit = unsafe { NSWorkspaceDidTerminateApplicationNotification };
    // SAFETY: a constant AppKit exports.
    let display = unsafe { NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification };
    let notices = [
        (activated, Notice::Front { fresh: false }),
        (hid, Notice::Front { fresh: false }),
        (unhid, Notice::Front { fresh: false }),
        (space, Notice::Front { fresh: true }),
        (woke, Notice::Front { fresh: true }),
        (screens_woke, Notice::Front { fresh: true }),
        (sleeps, Notice::Asleep),
        (screens_sleep, Notice::Asleep),
        (display, Notice::Motion),
    ];
    let heard = Rc::new(heard);
    let mut observers: Vec<_> = notices
        .into_iter()
        .map(|(name, notice)| {
            let heard = Rc::clone(&heard);
            Observer::new(&center, name, move |_| heard(notice), mtm)
        })
        .collect();
    observers.push(Observer::new(
        &center,
        quit,
        move |note| {
            if let Some(pid) = quitter(note) {
                heard(Notice::Quit(pid));
            }
        },
        mtm,
    ));
    Watch(observers)
}

/// The process a termination notice is about, if it's System Settings.
fn quitter(note: &NSNotification) -> Option<i32> {
    // SAFETY: a constant AppKit exports.
    let key = unsafe { NSWorkspaceApplicationKey };
    let app = note
        .userInfo()?
        .objectForKey(key.as_ref())?
        .downcast::<NSRunningApplication>()
        .ok()?;
    let bundle = app.bundleIdentifier()?.to_string();
    settings_process(&bundle, app.processIdentifier())
}

/// `pid`, when `bundle` is System Settings'.
fn settings_process(bundle: &str, pid: i32) -> Option<i32> {
    (bundle == SETTINGS && pid > 0).then_some(pid)
}

/// `owner`'s listed windows. Each entry's owner is read first, and another app's entry is
/// dropped there, so nothing else of it is decoded. An entry missing a field is skipped.
fn owned(list: CFRetained<CFArray>, owner: i32) -> Vec<Window> {
    // SAFETY: the window list is an array of dictionaries keyed by strings.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<Entry>>(list) };
    (0..list.len())
        .filter_map(|index| list.get(index))
        .filter_map(|entry| window_of(owner, |key| entry.get(key)))
        .collect()
}

/// The window an entry describes, if `owner`'s, reading its fields through `field`.
fn window_of(
    owner: i32,
    field: impl Fn(&CFString) -> Option<CFRetained<CFType>>,
) -> Option<Window> {
    // SAFETY: a constant string Quartz exports.
    let owner_key = unsafe { kCGWindowOwnerPID };
    let number_at = |key: &CFString| field(key)?.downcast::<CFNumber>().ok();
    if number_at(owner_key)?.as_i32()? != owner {
        return None;
    }
    // SAFETY: a constant string Quartz exports.
    let number = unsafe { kCGWindowNumber };
    // SAFETY: a constant string Quartz exports.
    let layer = unsafe { kCGWindowLayer };
    // SAFETY: a constant string Quartz exports.
    let bounds = unsafe { kCGWindowBounds };
    // SAFETY: a constant string Quartz exports.
    let on_screen = unsafe { kCGWindowIsOnscreen };
    Some(Window {
        id: u32::try_from(number_at(number)?.as_i64()?).ok()?,
        layer: number_at(layer)?.as_i32()?,
        bounds: area(field(bounds)?.downcast::<CFDictionary>().ok()?)?,
        on_screen: field(on_screen)
            .and_then(|flag| flag.downcast::<CFBoolean>().ok())
            .is_some_and(|flag| flag.as_bool()),
    })
}

/// The window's bounds, in desktop points with y growing down.
#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "desktop points fit f32, which placement takes"
)]
fn area(bounds: CFRetained<CFDictionary>) -> Option<Area> {
    // SAFETY: a window's bounds are a dictionary of numbers keyed by strings.
    let bounds = unsafe { CFRetained::cast_unchecked::<Entry>(bounds) };
    let side = |name: &'static str| {
        bounds
            .get(&CFString::from_static_str(name))?
            .downcast::<CFNumber>()
            .ok()?
            .as_f64()
            .map(|value| value as f32)
    };
    Some(Area {
        x: side("X")?,
        y: side("Y")?,
        width: side("Width")?,
        height: side("Height")?,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// The keys an entry was asked for, and what it holds: only its owner's process id.
    fn asked(owner: i32, listed: i32) -> (Option<Window>, Vec<String>) {
        let keys = RefCell::new(Vec::new());
        let window = window_of(owner, |key| {
            keys.borrow_mut().push(key.to_string());
            // SAFETY: a constant string Quartz exports.
            let owner_key = unsafe { kCGWindowOwnerPID };
            (key == owner_key).then(|| CFNumber::new_i32(listed).into())
        });
        (window, keys.into_inner())
    }

    /// Another app's entry is dropped after its owner is read, with nothing else of it decoded;
    /// System Settings' own goes on to its fields. Mutation: decode the fields before the owner.
    /// Only System Settings' own quit is heard, with its process. Mutation: hear any app's.
    #[test]
    fn only_system_settings_quitting_is_heard() {
        assert_eq!(settings_process(SETTINGS, 41), Some(41));
        assert_eq!(settings_process("com.apple.TextEdit", 42), None);
        assert_eq!(settings_process(SETTINGS, 0), None, "no process");
    }

    #[test]
    fn another_app_s_window_is_dropped_at_its_owner() {
        let (window, keys) = asked(1, 2);
        assert_eq!(window, None);
        assert_eq!(keys, ["kCGWindowOwnerPID"]);
        let (window, keys) = asked(1, 1);
        assert_eq!(window, None, "its number is missing");
        assert_eq!(keys, ["kCGWindowOwnerPID", "kCGWindowNumber"]);
    }
}
