//! Which application comes to the front, heard only while an overlay drawing shows. The shared
//! rule (`app_switch`) decides what that means; this only reports the frontmost process.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidActivateApplicationNotification};

use super::desktop::Observer;

/// Where the hook reports each process.
type Route = Rc<dyn Fn(u32)>;

struct Hook {
    /// The workspace notice's observer, removed as it drops.
    #[expect(dead_code, reason = "held for its drop")]
    observer: Observer,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// The hook couldn't be set, so an app switch leaves the drawings up.
#[derive(Debug, thiserror::Error)]
#[error("can't hear which application is in front; drawings stay through an app switch")]
pub struct Unhooked;

/// Tells `route` the process of the application in front now, then of each application that
/// comes to the front, until [`stop`]; 0 for an application no process could be named for. Call
/// it on the main thread: the workspace posts its notice there, and so does `route`. A second
/// start replaces the first.
/// # Errors
/// [`Unhooked`] when this isn't the main thread.
pub fn start(route: impl Fn(u32) + 'static) -> Result<(), Unhooked> {
    let route: Route = Rc::new(route);
    let mtm = MainThreadMarker::new().ok_or(Unhooked)?;
    // Drop the replaced observer before the new one registers, so only one route can hear a
    // notice delivered during the initial callback.
    drop(HOOK.take());
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let heard = Rc::clone(&route);
    // SAFETY: a constant AppKit exports.
    let activated = unsafe { NSWorkspaceDidActivateApplicationNotification };
    let observer = Observer::new(&center, activated, move |_| heard(frontmost()), mtm);
    HOOK.set(Some(Hook { observer }));
    route(frontmost());
    Ok(())
}

/// Stops reporting: the observer is removed with the hook.
pub fn stop() {
    let _stopped = HOOK.take();
}

/// The frontmost application's process, or 0 when none is known.
fn frontmost() -> u32 {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map_or(0, |app| process(app.processIdentifier()))
}

/// A process id as the shared rule takes it: a positive one, or 0 for unknown.
fn process(pid: i32) -> u32 {
    u32::try_from(pid).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::process;

    #[test]
    fn only_a_positive_process_is_known() {
        assert_eq!(process(41), 41);
        assert_eq!(process(0), 0);
        assert_eq!(process(-1), 0);
    }
}
