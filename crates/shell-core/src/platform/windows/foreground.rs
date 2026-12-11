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

thread_local! {
    /// The UI thread's hook and where it reports, from `start` to `stop`.
    static HOOK: RefCell<Option<(HWINEVENTHOOK, Route)>> = const { RefCell::new(None) };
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
/// [`Unhooked`] when Windows refuses the hook; nothing is reported then.
pub fn start(route: impl Fn(u32) + 'static) -> Result<(), Unhooked> {
    stop();
    // SAFETY: an out-of-context hook calls back on this thread while it reads messages.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if hook.is_invalid() {
        return Err(Unhooked);
    }
    let route: Route = Rc::new(route);
    HOOK.set(Some((hook, Rc::clone(&route))));
    route(process_of(foreground()));
    Ok(())
}

/// Removes this thread's hook and drops its route; with none set it does nothing.
pub fn stop() {
    if let Some((hook, _)) = HOOK.take() {
        // SAFETY: the hook was set on this thread by `start` and is removed once.
        let removed = unsafe { UnhookWinEvent(hook) }.as_bool();
        // A hook Windows kept calls `changed`, which finds no route and reports nothing.
        if !removed {
            tracing::warn!("the foreground hook couldn't be removed");
        }
    }
}

/// A window came to the front. Out of context, so on the thread that set the hook; the route is
/// called with no borrow held, so it may stop or restart the hook.
unsafe extern "system" fn changed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let route = HOOK.with_borrow(|hook| hook.as_ref().map(|(_, route)| Rc::clone(route)));
    if let Some(route) = route {
        route(process_of(hwnd));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::{start, stop};

    /// A route that counts its reports, and a handle that tells whether the hook still holds it.
    fn route() -> (impl Fn(u32) + 'static, Rc<Cell<usize>>) {
        let reports = Rc::new(Cell::new(0));
        let counted = Rc::clone(&reports);
        (move |_| counted.set(counted.get() + 1), reports)
    }

    #[test]
    fn a_start_reports_once_and_holds_its_route_until_the_next_start_or_stop() {
        let (first, first_reports) = route();
        let (second, second_reports) = route();
        start(first).expect("the hook is set");
        assert_eq!(first_reports.get(), 1);
        assert_eq!(Rc::strong_count(&first_reports), 2);
        start(second).expect("the hook is set again");
        assert_eq!(Rc::strong_count(&first_reports), 1);
        assert_eq!((first_reports.get(), second_reports.get()), (1, 1));
        stop();
        assert_eq!(Rc::strong_count(&second_reports), 1);
        stop();
        assert_eq!(Rc::strong_count(&second_reports), 1);
    }
}
