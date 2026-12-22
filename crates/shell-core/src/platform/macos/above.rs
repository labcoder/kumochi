//! Keeps a window of ours directly above another app's window, so whatever covers that window
//! covers ours. `AppKit`'s own ordering does it for any app's window number, with no permission
//! and without activating anything (measured on macOS 26.5). The system doesn't keep it: when
//! the host comes forward ours is left under it, which the host's watch tells as a move.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWindowOrderingMode};

use super::host::looked;
use crate::platform::host::{AboveError, HostId};

/// Orders our window number `own` directly above host `id`; nothing is ordered when it's
/// already there. Our window must be on the ordinary level: on a floating one the level wins
/// and it shows over every window, so that is refused. Off the main thread, or for a window
/// number that isn't ours, nothing happens.
pub(crate) fn place_above(own: usize, id: HostId) -> Result<(), AboveError> {
    let mtm = MainThreadMarker::new().ok_or(AboveError)?;
    let (_, over) = looked(id).ok_or(AboveError)?;
    if over.and_then(|number| usize::try_from(number).ok()) == Some(own) {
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
