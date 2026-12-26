//! The permission to read and use other apps, as macOS tells this process: Accessibility, which
//! macOS 27 names Device Control and Data Access and 27.3 gives per app as System & App
//! Protection Override. Reads, and the one request a person's press sends: nothing here reads or
//! controls another app. How it fits: docs/development/permissions.md.

use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::OnceLock;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
use objc2_foundation::NSProcessInfo;

use crate::grants::ControlPane;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    /// Whether macOS trusts this process as an accessibility client, read without prompting.
    fn AXIsProcessTrusted() -> u8;
    /// The same, with options: to inform the person, or to name the apps the question is about.
    fn AXIsProcessTrustedWithOptions(options: Option<&CFDictionary>) -> u8;
    /// The option that asks macOS to inform the person.
    static kAXTrustedCheckOptionPrompt: Option<&'static CFString>;
}

/// What macOS says of this process, read without prompting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlAccess {
    /// Trusted for at least one app.
    pub trusted: bool,
    /// Trusted for every app; none where this macOS has no such question to put.
    pub all: Option<bool>,
    /// The pane this macOS keeps the permission in.
    pub pane: ControlPane,
}

/// Reads the permission now, off the main thread; never prompts.
pub fn access() -> ControlAccess {
    // SAFETY: a query that takes nothing and never prompts.
    let trusted = unsafe { AXIsProcessTrusted() } != 0;
    ControlAccess {
        trusted,
        all: trusted.then(all_apps).flatten(),
        pane: pane(),
    }
}

/// Asks macOS to inform the person and to list this app as one that asked. Only a person's press
/// calls this.
pub fn request() {
    // SAFETY: reads a constant the linked framework exports.
    let Some(prompt) = (unsafe { kAXTrustedCheckOptionPrompt }) else {
        return;
    };
    let options =
        CFDictionary::<CFString, CFBoolean>::from_slices(&[prompt], &[CFBoolean::new(true)]);
    // SAFETY: the dictionary outlives the call, which only reads it.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
}

/// The pane on this macOS, read once.
pub fn pane() -> ControlPane {
    static PANE: OnceLock<ControlPane> = OnceLock::new();
    *PANE.get_or_init(|| {
        let version = NSProcessInfo::processInfo().operatingSystemVersion();
        pane_of(version.majorVersion, version.minorVersion)
    })
}

/// macOS 27 renamed the pane, and 27.3 moved an app without the assistive entitlement to a new one.
fn pane_of(major: isize, minor: isize) -> ControlPane {
    match (major, minor) {
        (..27, _) => ControlPane::Accessibility,
        (27, ..3) => ControlPane::DeviceControl,
        _ => ControlPane::Override,
    }
}

/// Whether macOS trusts this process for every app: the question macOS 27.3 added, put only where
/// the running system exports both of its names.
fn all_apps() -> Option<bool> {
    let target = exported(c"kAXTrustedCheckOptionTargetBundleIdentifier")?;
    let every = exported(c"kAXTrustedCheckTargetAllApplications")?;
    let options = CFDictionary::<CFString, CFString>::from_slices(&[target], &[every]);
    // SAFETY: the dictionary outlives the call, which only reads it and, without the prompt
    // option, never prompts.
    Some(unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) } != 0)
}

/// The string constant the loaded system frameworks export as `name`; none where they don't.
fn exported(name: &CStr) -> Option<&'static CFString> {
    // SAFETY: looks a NUL-terminated name up among the images already loaded and loads nothing;
    // an absent name gives null.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    let constant = NonNull::new(symbol.cast::<Option<&'static CFString>>())?;
    // SAFETY: both names this module asks for are `CFStringRef` constants of a system framework,
    // which stays loaded and never writes them.
    unsafe { constant.read() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutations: keep the old name on macOS 27, or take 27.2 for the system that gives it per app.
    #[test]
    fn the_pane_follows_the_system_s_version() {
        for (major, minor, pane) in [
            (14, 0, ControlPane::Accessibility),
            (26, 5, ControlPane::Accessibility),
            (27, 0, ControlPane::DeviceControl),
            (27, 2, ControlPane::DeviceControl),
            (27, 3, ControlPane::Override),
            (27, 10, ControlPane::Override),
            (28, 0, ControlPane::Override),
        ] {
            assert_eq!(pane_of(major, minor), pane, "{major}.{minor}");
        }
    }
}
