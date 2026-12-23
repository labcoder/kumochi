//! Keeps a window of ours directly above another app's window, so whatever covers that window
//! covers ours. `AppKit`'s own ordering does it for any app's window number, with no permission
//! and without activating anything (measured on macOS 26.5). The system doesn't keep it: when
//! the host comes forward ours is left under it, which the host's watch tells as a move. It
//! may also keep a window of the host's app between the two, as it does while the host is
//! recorded or shared, so ours counts as placed while it's the nearest of ours in front.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWindowOrderingMode};

use super::host::looked;
use crate::platform::host::{AboveError, HostId};
use crate::platform::mac_host::must_order;

/// Orders our window number `own` directly above host `id`. Nothing is ordered while it's
/// already the nearest window of ours in front of the host, whatever stands between them, so
/// ordering never fights the system or another app over the place directly above. Our window
/// must be on the ordinary level: on a floating one the level wins and it shows over every
/// window, so that is refused, and so is a host that isn't on screen now. Off the main thread,
/// or for a window number that isn't ours, nothing happens.
// shortcut: another app's window that ends up between ours and the host, as when all our
// windows are brought forward at once, covers the host and not ours until the host is next
// raised; the list can't tell it from a window kept there on purpose.
pub(crate) fn place_above(own: usize, id: HostId) -> Result<(), AboveError> {
    let mtm = MainThreadMarker::new().ok_or(AboveError)?;
    let (host, over) = looked(id).ok_or(AboveError)?;
    if !must_order(&host, over, own)? {
        return Ok(());
    }
    let window = NSApplication::sharedApplication(mtm)
        .windowWithWindowNumber(isize::try_from(own).map_err(|_| AboveError)?)
        .ok_or(AboveError)?;
    if window.level() != NSNormalWindowLevel {
        return Err(AboveError);
    }
    window.orderWindow_relativeTo(
        NSWindowOrderingMode::Above,
        isize::try_from(id.window).map_err(|_| AboveError)?,
    );
    Ok(())
}
