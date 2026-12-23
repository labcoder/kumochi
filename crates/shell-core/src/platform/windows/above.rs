//! Keeps a window of ours directly above another app's window in the z-order, so whatever
//! covers that window covers ours. One `SetWindowPos` on our own window, which never activates
//! and sends nothing into the other app's thread.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GetWindow, GetWindowInfo, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WINDOWINFO, WS_EX_TOPMOST,
};

use super::host::id_of;
use crate::platform::host::{AboveError, HostId};

/// Puts `own` directly above host `id`; nothing moves when it's already there. Our window ends
/// in the host's band: always-on-top with an always-on-top host, ordinary with an ordinary one.
/// Nothing is ordered for a host that is gone or is another process's or thread's window by
/// now, or for a window that isn't this thread's own. After an ordering that can't be confirmed
/// it fails too, and ours may have moved.
pub(crate) fn place_above(own: usize, id: HostId) -> Result<(), AboveError> {
    let own = handle(own);
    let host = handle(id.window);
    // SAFETY: a plain read of the calling thread's id.
    let this_thread = unsafe { GetCurrentThreadId() };
    if id_of(host) != id || id_of(own).thread != this_thread {
        return Err(AboveError);
    }
    let after = match wanted(own, host)? {
        None => return Ok(()),
        Some(Slot::After(window)) => window,
        Some(Slot::Top) => HWND_TOP,
        Some(Slot::Topmost) => HWND_TOPMOST,
        Some(Slot::NoTopmost) => HWND_NOTOPMOST,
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
    match wanted(own, host)? {
        None => Ok(()),
        Some(_) => Err(AboveError),
    }
}

/// Where `own` must go to be directly above `host`, read now; none when it's there. Fails when
/// either window, or the one just above the host, is no window any more.
fn wanted(own: HWND, host: HWND) -> Result<Option<Slot<HWND>>, AboveError> {
    let read = |window| band(window).ok_or(AboveError);
    let over = match above(host) {
        Some(window) => Some((window, read(window)?)),
        None => None,
    };
    Ok(slot(over, read(host)?, (own, read(own)?)))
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

/// The slot directly above a host, given the window just above it with its band, the host's
/// band, and our own window with its band; none when ours is there already. Behind an
/// always-on-top window above an ordinary host, ours would join the always-on-top band and show
/// over every ordinary window, so it goes to the top of the host's own band instead. For the
/// same reason ours just above the host isn't there while it's in another band: the last
/// always-on-top window sits just above the first ordinary one.
fn slot<H: Copy + PartialEq>(
    over: Option<(H, Band)>,
    host: Band,
    own: (H, Band),
) -> Option<Slot<H>> {
    match (over, host, own.1) {
        (Some((window, band)), ..) if band == host => {
            (window != own.0).then_some(Slot::After(window))
        }
        (_, Band::Topmost, _) => Some(Slot::Topmost),
        (_, Band::Ordinary, Band::Topmost) => Some(Slot::NoTopmost),
        (_, Band::Ordinary, Band::Ordinary) => Some(Slot::Top),
    }
}

/// The window just above `window`; none at the top of the z-order or for a stale handle.
fn above(window: HWND) -> Option<HWND> {
    // SAFETY: a stale handle only fails the call.
    unsafe { GetWindow(window, GW_HWNDPREV) }.ok()
}

/// A window's band; none for a handle that is no window any more.
fn band(window: HWND) -> Option<Band> {
    let mut info = WINDOWINFO {
        cbSize: u32::try_from(size_of::<WINDOWINFO>()).ok()?,
        ..WINDOWINFO::default()
    };
    // SAFETY: `info` is sized for the call and outlives it; a stale handle only fails it.
    unsafe { GetWindowInfo(window, &raw mut info) }.ok()?;
    Some(if info.dwExStyle.0 & WS_EX_TOPMOST.0 == 0 {
        Band::Ordinary
    } else {
        Band::Topmost
    })
}

fn handle(window: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(window))
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_BOTTOM, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WINDOW_EX_STYLE, WS_DISABLED, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::Band::{Ordinary, Topmost};
    use super::{Slot, above, band, id_of, place_above, slot};
    use crate::platform::host::AboveError;

    /// Mutations: go behind an always-on-top window above an ordinary host; leave an
    /// always-on-top window of ours in its band; put ours under an always-on-top host; take
    /// ours just above the host as there, whatever its band; order ours again when it's there.
    #[test]
    fn the_slot_is_directly_above_the_host_in_the_hosts_own_band() {
        let (ordinary, topmost) = ((9, Ordinary), (9, Topmost));
        assert_eq!(
            slot(Some((7, Ordinary)), Ordinary, ordinary),
            Some(Slot::After(7))
        );
        assert_eq!(
            slot(Some((7, Ordinary)), Ordinary, topmost),
            Some(Slot::After(7))
        );
        assert_eq!(
            slot(Some((7, Topmost)), Topmost, ordinary),
            Some(Slot::After(7))
        );
        assert_eq!(
            slot(Some((7, Topmost)), Ordinary, ordinary),
            Some(Slot::Top)
        );
        assert_eq!(
            slot(Some((7, Topmost)), Ordinary, topmost),
            Some(Slot::NoTopmost)
        );
        assert_eq!(slot(None, Ordinary, ordinary), Some(Slot::Top));
        assert_eq!(slot(None, Ordinary, topmost), Some(Slot::NoTopmost));
        assert_eq!(slot(None, Topmost, ordinary), Some(Slot::Topmost));
        assert_eq!(slot(None, Topmost, topmost), Some(Slot::Topmost));
        assert_eq!(slot(Some(ordinary), Ordinary, ordinary), None, "there");
        assert_eq!(slot(Some(topmost), Topmost, topmost), None, "there");
        assert_eq!(
            slot(Some(topmost), Ordinary, topmost),
            Some(Slot::NoTopmost),
            "the last always-on-top window just above the first ordinary one isn't there"
        );
    }

    /// The tests with real windows share one z-order, so they run one at a time.
    fn alone() -> MutexGuard<'static, ()> {
        static ORDER: Mutex<()> = Mutex::new(());
        ORDER.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// With real windows: ours goes directly above the host from the bottom, again after the
    /// host is raised over it, and out of the always-on-top band for an ordinary host.
    #[test]
    fn our_window_goes_directly_above_the_host_and_back_after_a_raise() {
        let _alone = alone();
        let [host, own] = [(); 2].map(|()| window());
        let ours = own.0.expose_provenance();
        order(own, HWND_BOTTOM);
        assert_ne!(above(host), Some(own));
        assert_eq!(place_above(ours, id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(place_above(ours, id_of(host)), Ok(()), "already there");

        order(host, HWND_TOP);
        assert_ne!(above(host), Some(own), "the raised host is over ours");
        assert_eq!(place_above(ours, id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));

        order(own, HWND_TOPMOST);
        assert_eq!(band(own), Some(Topmost));
        order(host, HWND_TOP);
        assert_eq!(place_above(ours, id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(
            band(own),
            Some(Ordinary),
            "ours leaves the always-on-top band"
        );

        // SAFETY: destroys this thread's own test window.
        unsafe { DestroyWindow(host) }.expect("the host is destroyed");
        // SAFETY: destroys this thread's own test window.
        unsafe { DestroyWindow(own) }.expect("ours is destroyed");
    }

    /// Ours as the last always-on-top window is just above the first ordinary one, and still
    /// shows over every ordinary window: being adjacent isn't being placed. A thread's first
    /// window owns its hidden input window, which Windows keeps just above it, so the host
    /// here is the second.
    #[test]
    fn an_always_on_top_window_of_ours_just_above_an_ordinary_host_is_moved_into_its_band() {
        let _alone = alone();
        let [first, host, own] = [(); 3].map(|()| window());
        order(host, HWND_TOP);
        order(own, HWND_TOPMOST);
        if let Some(last) = above(host).filter(|last| *last != own) {
            order(own, last);
        }
        assert_eq!(above(host), Some(own), "ours is the last always-on-top one");
        assert_eq!(band(own), Some(Topmost));
        assert_eq!(place_above(own.0.expose_provenance(), id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(band(own), Some(Ordinary));
        for window in [first, host, own] {
            // SAFETY: destroys this thread's own test window.
            unsafe { DestroyWindow(window) }.expect("a test window is destroyed");
        }
    }

    /// A host that is gone, a handle that is another thread's window by now, or a window that
    /// isn't ours: each fails before anything is ordered, so ours stays where it was.
    /// Mutations: order before checking the host; take any live host handle as the host.
    #[test]
    fn nothing_is_ordered_for_a_host_that_is_gone_or_a_window_that_is_not_ours() {
        let _alone = alone();
        let [host, other, own] = [(); 3].map(|()| window());
        let ours = own.0.expose_provenance();
        let gone = id_of(host);
        order(own, other);
        assert_eq!(above(own), Some(other), "ours is right behind another");
        // SAFETY: destroys this thread's own test window.
        unsafe { DestroyWindow(host) }.expect("the host is destroyed");
        assert_eq!(
            place_above(ours, gone),
            Err(AboveError),
            "a host that is gone"
        );
        assert_eq!(above(own), Some(other), "ours didn't move");
        assert_eq!(band(host), None, "a window that is gone has no band");
        let mut another = id_of(other);
        another.thread += 1;
        assert_eq!(
            place_above(ours, another),
            Err(AboveError),
            "the handle is another thread's window now"
        );
        assert_eq!(above(own), Some(other), "ours didn't move");
        assert_eq!(
            place_above(0, id_of(other)),
            Err(AboveError),
            "no window of ours"
        );
        for window in [other, own] {
            // SAFETY: destroys this thread's own test window.
            unsafe { DestroyWindow(window) }.expect("a test window is destroyed");
        }
    }
}
