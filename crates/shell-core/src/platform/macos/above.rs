//! Keeps windows of ours directly above another app's window, so whatever covers that window
//! covers ours. `AppKit`'s own ordering does it for any app's window number, with no permission
//! and without activating anything (measured on macOS 26.5). The system doesn't keep it: when
//! the host comes forward ours is left under it, which the host's watch tells as a move. It
//! may also keep a window of the host's app between the two, as it does while the host is
//! recorded or shared, so ours counts as placed while it's the nearest of ours in front.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWindowOrderingMode};

use super::host::{entry, on_screen};
use crate::platform::host::{AboveError, HostId};
use crate::platform::mac_host::must_order;

/// Orders our window numbers `own`, front to back, directly above host `id`. Nothing is ordered
/// while they are already the nearest windows of ours in front of the host, in that order and
/// whatever stands between them, so ordering never fights the system or another app over the
/// place directly above. Our windows must be on the ordinary level: on a floating one the level
/// wins and it shows over every window, so that is refused, and so is a host that isn't on screen
/// now. Off the main thread, or for a window number that isn't ours, nothing happens.
// shortcut: another app's window that ends up between ours and the host, as when all our
// windows are brought forward at once, covers the host and not ours until the host is next
// raised; the list can't tell it from a window kept there on purpose.
pub(crate) fn place_above(own: &[usize], id: HostId) -> Result<(), AboveError> {
    let mtm = MainThreadMarker::new().ok_or(AboveError)?;
    if !unordered(own, id)? {
        return Ok(());
    }
    let app = NSApplication::sharedApplication(mtm);
    let windows = own
        .iter()
        .map(|number| {
            app.windowWithWindowNumber(isize::try_from(*number).ok()?)
                .filter(|window| window.level() == NSNormalWindowLevel)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(AboveError)?;
    let mut under = isize::try_from(id.window).map_err(|_| AboveError)?;
    for window in windows.iter().rev() {
        window.orderWindow_relativeTo(NSWindowOrderingMode::Above, under);
        under = window.windowNumber();
    }
    Ok(())
}

/// Whether the screen's list, read now, has `own` out of that order.
fn unordered(own: &[usize], id: HostId) -> Result<bool, AboveError> {
    let list = on_screen();
    let host = entry(&list, id).ok_or(AboveError)?;
    let process = i32::try_from(std::process::id()).map_err(|_| AboveError)?;
    if own.is_empty() {
        return Err(AboveError);
    }
    must_order(&list, &host, process, own)
}

/// Whether `own` stand as [`place_above`] would have them, read again: `AppKit` says nothing of
/// an order that didn't take.
pub(crate) fn stands_above(own: &[usize], id: HostId) -> bool {
    unordered(own, id) == Ok(false)
}
