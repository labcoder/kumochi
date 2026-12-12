//! Which process's window comes to the front, heard only while an overlay drawing shows. The
//! shared rule (`app_switch`) decides what that means; this hook is not the screen watch's,
//! whose foreground change is folded into one bit with the mouse and the keys.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT};

use super::presence::focus::{foreground, process_of};

/// Where the hook reports each process.
type Route = Rc<dyn Fn(u32)>;

struct Hook {
    handle: HWINEVENTHOOK,
    route: Option<Route>,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// The hook couldn't be set, so an app switch leaves the drawings up.
#[derive(Debug, thiserror::Error)]
#[error("can't hear which window is in front; drawings stay through an app switch")]
pub struct Unhooked;

/// Tells `route` the process of the window in front now, then of each window that comes to the
/// front, until [`stop`]; 0 for a window no process could be named for. Call it on the UI
/// thread: the hook calls back there, between its messages, and so does `route`. A second start
/// replaces the first.
/// # Errors
/// [`Unhooked`] when Windows refuses the hook or the previous hook couldn't be removed.
pub fn start(route: impl Fn(u32) + 'static) -> Result<(), Unhooked> {
    let route: Route = Rc::new(route);
    install(Rc::clone(&route), register, unregister)?;
    route(process_of(foreground()));
    Ok(())
}

fn register() -> HWINEVENTHOOK {
    // SAFETY: an out-of-context hook calls back on this thread while it reads messages.
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    }
}

fn unregister(hook: HWINEVENTHOOK) -> bool {
    // SAFETY: the handle belongs to the hook set on this thread, retained only until removal.
    unsafe { UnhookWinEvent(hook) }.as_bool()
}

fn install(
    route: Route,
    register: impl FnOnce() -> HWINEVENTHOOK,
    unregister: impl FnOnce(HWINEVENTHOOK) -> bool,
) -> Result<(), Unhooked> {
    if !release(unregister) {
        return Err(Unhooked);
    }
    let handle = register();
    if handle.is_invalid() {
        return Err(Unhooked);
    }
    HOOK.set(Some(Hook {
        handle,
        route: Some(route),
    }));
    Ok(())
}

/// Disarms immediately. A failed removal is retried on the next stop or start.
pub fn stop() {
    if !release(unregister) {
        tracing::warn!("the foreground hook couldn't be removed");
    }
}

fn release(unregister: impl FnOnce(HWINEVENTHOOK) -> bool) -> bool {
    let Some(mut hook) = HOOK.take() else {
        return true;
    };
    if unregister(hook.handle) {
        return true;
    }
    hook.route = None;
    HOOK.set(Some(hook));
    false
}

/// A window came to the front. Out of context, so on the thread that set the hook; the route is
/// called with no borrow held, so it may stop or restart the hook.
unsafe extern "system" fn changed(
    hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let route = HOOK.try_with(|current| {
        let current = current.borrow();
        let active = current.as_ref().filter(|active| active.handle == hook)?;
        active.route.as_ref().map(Rc::clone)
    });
    if let Ok(Some(route)) = route {
        route(process_of(hwnd));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::{HOOK, HWINEVENTHOOK, HWND, changed, install, release, start, stop};

    /// Counts deliveries without inspecting the foreground process.
    fn route() -> (impl Fn(u32) + 'static, Rc<Cell<usize>>) {
        let reports = Rc::new(Cell::new(0));
        let counted = Rc::clone(&reports);
        (move |_| counted.set(counted.get() + 1), reports)
    }

    #[test]
    fn only_the_current_hook_can_report_to_the_current_route() {
        let (first, first_reports) = route();
        let (second, second_reports) = route();
        start(first).expect("the hook is set");
        assert_eq!(first_reports.get(), 1);
        start(second).expect("the hook is set again");
        let active = HOOK.with_borrow(|current| current.as_ref().unwrap().handle);
        let report = |hook| {
            // SAFETY: a synthetic event with an unnamed window; the hook is only compared.
            unsafe { changed(hook, 0, HWND::default(), 0, 0, 0, 0) };
        };
        report(HWINEVENTHOOK::default());
        assert_eq!((first_reports.get(), second_reports.get()), (1, 1));
        report(active);
        stop();
        report(active);
        stop();
        assert_eq!((first_reports.get(), second_reports.get()), (1, 2));
    }

    #[test]
    fn a_failed_removal_is_inert_and_blocks_rearming_until_cleanup_succeeds() {
        let old = HWINEVENTHOOK(std::ptr::without_provenance_mut(1));
        let new = HWINEVENTHOOK(std::ptr::without_provenance_mut(2));
        let (first, reports) = route();
        install(Rc::new(first), || old, |_| true).expect("first hook");
        assert!(!release(|_| false));
        // SAFETY: a synthetic event on the disarmed hook cannot reach the route.
        unsafe { changed(old, 0, HWND::default(), 0, 0, 0, 0) };
        assert_eq!(reports.get(), 0);
        let blocked = install(Rc::new(|_| {}), || panic!("stacked a hook"), |_| false);
        assert!(matches!(blocked, Err(super::Unhooked)));
        let (second, reports) = route();
        install(Rc::new(second), || new, |handle| handle == old).expect("cleanup retried");
        // SAFETY: a synthetic event with an unnamed window; the hook is only compared.
        unsafe { changed(new, 0, HWND::default(), 0, 0, 0, 0) };
        assert_eq!(reports.get(), 1);
        assert!(release(|handle| handle == new));
    }
}
