//! System Settings' windows, as the system's window list gives them without a permission: each
//! window's id, layer, bounds and on-screen flag, for the process whose bundle is System Settings.
//! Never a title, an owner name or pixels. Also the workspace's notices that it came forward or
//! stepped back. How it fits: docs/development/permissions.md.

use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidHideApplicationNotification,
    NSWorkspaceDidUnhideApplicationNotification, NSWorkspaceDidWakeNotification,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowIsOnscreen,
    kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_foundation::NSString;

use super::desktop::Observer;
use crate::grants::follow::Window;
use crate::grants::place::Area;

const SETTINGS: &str = "com.apple.systempreferences";

type Entry = CFDictionary<CFString, CFType>;

/// Every window System Settings has; none when it isn't running or the list is unavailable.
pub fn windows() -> Option<Vec<Window>> {
    let owner = process()?;
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::ExcludeDesktopElements, 0)?;
    Some(
        entries(list)
            .into_iter()
            .filter(|&(pid, _)| pid == owner)
            .map(|(_, window)| window)
            .collect(),
    )
}

/// Window `id`, while it's listed and System Settings' own.
pub fn window(id: u32) -> Option<Window> {
    let owner = process()?;
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    entries(list)
        .into_iter()
        .find(|&(pid, window)| pid == owner && window.id == id)
        .map(|(_, window)| window)
}

/// Whether System Settings is the front app.
pub fn in_front() -> bool {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| app.bundleIdentifier())
        .is_some_and(|bundle| bundle.to_string() == SETTINGS)
}

/// The workspace's notices that the front app changed, an app hid or came back, the Space changed
/// or the Mac woke: each calls `heard` on the main thread while the watch lives, with whether the
/// screen may have changed under a front app that stayed in front: a Space change or a wake.
pub struct Watch(#[expect(dead_code, reason = "held for its drop")] Vec<Observer>);

/// Watches from the main thread, which the observers' queue is.
pub fn watch(heard: impl Fn(bool) + Clone + 'static) -> Watch {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: each is a constant name AppKit exports.
    let names = unsafe {
        [
            (NSWorkspaceDidActivateApplicationNotification, false),
            (NSWorkspaceDidHideApplicationNotification, false),
            (NSWorkspaceDidUnhideApplicationNotification, false),
            (NSWorkspaceActiveSpaceDidChangeNotification, true),
            (NSWorkspaceDidWakeNotification, true),
        ]
    };
    Watch(
        names
            .into_iter()
            .map(|(name, fresh)| {
                let heard = heard.clone();
                Observer::new(&center, name, move |_| heard(fresh))
            })
            .collect(),
    )
}

/// System Settings' process id, while it runs.
fn process() -> Option<i32> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(SETTINGS))
        .firstObject()
        .map(|app| app.processIdentifier())
        .filter(|&pid| pid > 0)
}

/// Each listed window with its owner's process id. An entry missing a field is skipped.
fn entries(list: CFRetained<CFArray>) -> Vec<(i32, Window)> {
    // SAFETY: the window list is an array of dictionaries keyed by strings.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<Entry>>(list) };
    (0..list.len())
        .filter_map(|index| list.get(index))
        .filter_map(|entry| entry_of(&entry))
        .collect()
}

fn entry_of(entry: &Entry) -> Option<(i32, Window)> {
    // SAFETY: each key is a constant string Quartz exports.
    let (owner, number, layer, bounds, on_screen) = unsafe {
        (
            kCGWindowOwnerPID,
            kCGWindowNumber,
            kCGWindowLayer,
            kCGWindowBounds,
            kCGWindowIsOnscreen,
        )
    };
    let number_at = |key: &CFString| entry.get(key)?.downcast::<CFNumber>().ok();
    let window = Window {
        id: u32::try_from(number_at(number)?.as_i64()?).ok()?,
        layer: number_at(layer)?.as_i32()?,
        bounds: area(entry.get(bounds)?.downcast::<CFDictionary>().ok()?)?,
        on_screen: entry
            .get(on_screen)
            .and_then(|flag| flag.downcast::<CFBoolean>().ok())
            .is_some_and(|flag| flag.as_bool()),
    };
    Some((number_at(owner)?.as_i32()?, window))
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
