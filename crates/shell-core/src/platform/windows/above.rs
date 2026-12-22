//! Keeps a window of ours directly above another app's window in the z-order, so whatever
//! covers that window covers ours. One `SetWindowPos` on our own window, which never activates
//! and sends nothing into the other app's thread.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};

use crate::platform::host::{AboveError, HostId};

/// Puts `own` directly above host `id`; nothing moves when it's already there. Our window ends
/// in the host's band: always-on-top with an always-on-top host, ordinary with an ordinary one.
pub(crate) fn place_above(own: usize, id: HostId) -> Result<(), AboveError> {
    let own = handle(own);
    let host = handle(id.window);
    let over = above(host);
    if over == Some(own) {
        return Ok(());
    }
    let after = match slot(
        over.map(|window| (window, band(window))),
        band(host),
        band(own),
    ) {
        Slot::After(window) => window,
        Slot::Top => HWND_TOP,
        Slot::Topmost => HWND_TOPMOST,
        Slot::NoTopmost => HWND_NOTOPMOST,
    };
    // SAFETY: `own` is this thread's window; a stale handle on either side only fails the call.
    unsafe {
        SetWindowPos(
            own,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    }
    .map_err(|_| AboveError)?;
    if above(host) == Some(own) {
        Ok(())
    } else {
        Err(AboveError)
    }
}

/// Where our window goes in the z-order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot<H> {
    /// Right behind this window, the one just above the host.
    After(H),
    /// The top of the ordinary windows, for a window that is ordinary already.
    Top,
    /// The top of the ordinary windows, for a window that is always-on-top now.
    NoTopmost,
    /// The top of the always-on-top windows.
    Topmost,
}

/// Which part of the z-order a window is in: always-on-top windows are all above ordinary ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    Ordinary,
    Topmost,
}

/// The slot directly above a host, given the window just above it and the bands of that window,
/// the host and our own. Behind an always-on-top window above an ordinary host, ours would join
/// the always-on-top band and show over every ordinary window, so it goes to the top of the
/// host's own band instead.
fn slot<H>(over: Option<(H, Band)>, host: Band, own: Band) -> Slot<H> {
    match (over, host, own) {
        (Some((window, band)), ..) if band == host => Slot::After(window),
        (_, Band::Topmost, _) => Slot::Topmost,
        (_, Band::Ordinary, Band::Topmost) => Slot::NoTopmost,
        (_, Band::Ordinary, Band::Ordinary) => Slot::Top,
    }
}

/// The window just above `window`; none at the top of the z-order or for a stale handle.
fn above(window: HWND) -> Option<HWND> {
    // SAFETY: a stale handle only fails the call.
    unsafe { GetWindow(window, GW_HWNDPREV) }.ok()
}

fn band(window: HWND) -> Band {
    // SAFETY: a stale handle only returns 0.
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) };
    if u32::try_from(style & 0xFFFF_FFFF).unwrap_or(0) & WS_EX_TOPMOST.0 == 0 {
        Band::Ordinary
    } else {
        Band::Topmost
    }
}

fn handle(window: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(window))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_BOTTOM, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WINDOW_EX_STYLE, WS_DISABLED, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::Band::{Ordinary, Topmost};
    use super::{Slot, above, band, place_above, slot};
    use crate::platform::host::{AboveError, HostId};

    /// Mutations: go behind an always-on-top window above an ordinary host; leave an
    /// always-on-top window of ours in its band; put ours under an always-on-top host.
    #[test]
    fn the_slot_is_directly_above_the_host_in_the_hosts_own_band() {
        assert_eq!(
            slot(Some((7, Ordinary)), Ordinary, Ordinary),
            Slot::After(7)
        );
        assert_eq!(slot(Some((7, Ordinary)), Ordinary, Topmost), Slot::After(7));
        assert_eq!(slot(Some((7, Topmost)), Topmost, Ordinary), Slot::After(7));
        assert_eq!(slot(Some((7, Topmost)), Ordinary, Ordinary), Slot::Top);
        assert_eq!(slot(Some((7, Topmost)), Ordinary, Topmost), Slot::NoTopmost);
        let none = None::<(u8, super::Band)>;
        assert_eq!(slot(none, Ordinary, Ordinary), Slot::Top);
        assert_eq!(slot(none, Ordinary, Topmost), Slot::NoTopmost);
        assert_eq!(slot(none, Topmost, Ordinary), Slot::Topmost);
        assert_eq!(slot(none, Topmost, Topmost), Slot::Topmost);
    }

    /// A hidden, disabled window of the system STATIC class: it has a place in the z-order and
    /// never shows or takes focus.
    fn window() -> HWND {
        // SAFETY: creates a hidden, disabled window of a system class on this thread.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .expect("Windows creates a hidden test window")
    }

    fn order(window: HWND, after: HWND) {
        // SAFETY: `window` is this thread's own hidden test window.
        unsafe {
            SetWindowPos(
                window,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
        .expect("a hidden test window reorders");
    }

    fn id(window: HWND) -> HostId {
        HostId {
            window: window.0.expose_provenance(),
            process: 0,
            thread: 0,
        }
    }

    /// With real windows: ours goes directly above the host from the bottom, again after the
    /// host is raised over it, and out of the always-on-top band for an ordinary host.
    #[test]
    fn our_window_goes_directly_above_the_host_and_back_after_a_raise() {
        let [host, own] = [(); 2].map(|()| window());
        let ours = own.0.expose_provenance();
        order(own, HWND_BOTTOM);
        assert_ne!(above(host), Some(own));
        assert_eq!(place_above(ours, id(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(place_above(ours, id(host)), Ok(()), "already there");

        order(host, HWND_TOP);
        assert_ne!(above(host), Some(own), "the raised host is over ours");
        assert_eq!(place_above(ours, id(host)), Ok(()));
        assert_eq!(above(host), Some(own));

        order(own, HWND_TOPMOST);
        assert_eq!(band(own), Topmost);
        order(host, HWND_TOP);
        assert_eq!(place_above(ours, id(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(band(own), Ordinary, "ours leaves the always-on-top band");

        // SAFETY: destroys this thread's own test window.
        unsafe { DestroyWindow(host) }.expect("the host is destroyed");
        assert_eq!(
            place_above(ours, id(host)),
            Err(AboveError),
            "a host that is gone"
        );
        // SAFETY: destroys this thread's own test window.
        unsafe { DestroyWindow(own) }.expect("ours is destroyed");
    }
}
