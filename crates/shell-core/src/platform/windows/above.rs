//! Keeps windows of ours directly above another app's window in the z-order, so whatever
//! covers that window covers ours. One `SetWindowPos` on each window of ours that moves, which
//! never activates and sends nothing into the other app's thread.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GetWindow, GetWindowInfo, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WINDOWINFO, WS_EX_TOPMOST,
};

use super::host::id_of;
use crate::platform::host::{AboveError, HostId};

/// Puts `own`, front to back, directly above host `id` and each other; nothing moves when they are
/// already there. They end in the host's band: always-on-top with an always-on-top host, ordinary
/// with an ordinary one. Nothing is ordered for a host that is gone or is another process's or
/// thread's window by now, or unless every one of ours is this thread's own. After an ordering that
/// can't be confirmed it fails too, and any of ours may have moved.
// shortcut: a host with nothing ordinary above it sends ours to the top of the ordinary windows,
// and Windows doesn't always put a window there for a thread that isn't in front (seen with
// hidden test windows, not with a real app in front, whose own input windows sit above it).
// Then the order isn't confirmed and this fails; go through the always-on-top band if a real
// host shows it.
pub(crate) fn place_above(own: &[usize], id: HostId) -> Result<(), AboveError> {
    let host = handle(id.window);
    // SAFETY: a plain read of the calling thread's id.
    let this_thread = unsafe { GetCurrentThreadId() };
    let ours = |window: &usize| id_of(handle(*window)).thread == this_thread;
    if id_of(host) != id || !own.iter().all(ours) {
        return Err(AboveError);
    }
    let (first, behind) = own.split_first().ok_or(AboveError)?;
    if stacked(own, host)? {
        return Ok(());
    }
    if let Some(slot) = wanted(handle(*first), host)? {
        let after = match slot {
            Slot::After(window) => window,
            Slot::Top => HWND_TOP,
            Slot::Topmost => HWND_TOPMOST,
            Slot::NoTopmost => HWND_NOTOPMOST,
        };
        order(handle(*first), after)?;
    }
    // Each goes right behind the one before it, so between that and the host.
    for (window, after) in behind.iter().zip(own) {
        order(handle(*window), handle(*after))?;
    }
    if stacked(own, host)? {
        Ok(())
    } else {
        Err(AboveError)
    }
}

/// Puts `own` right behind `after`, or at the edge of a band it names.
fn order(own: HWND, after: HWND) -> Result<(), AboveError> {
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
    .map_err(|_| AboveError)
}

/// Whether `own`, front to back, are directly above `host` and each other, in its band.
fn stacked(own: &[usize], host: HWND) -> Result<bool, AboveError> {
    let mut under = host;
    for window in own.iter().rev().map(|window| handle(*window)) {
        if wanted(window, under)?.is_some() {
            return Ok(false);
        }
        under = window;
    }
    Ok(true)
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
    use std::sync::mpsc::{self, TryRecvError};
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_BOTTOM, HWND_TOP, HWND_TOPMOST, MSG, PM_REMOVE,
        PeekMessageW, WINDOW_EX_STYLE, WS_DISABLED, WS_POPUP,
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
        super::order(window, after).expect("a hidden test window reorders");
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
        assert_eq!(place_above(&[ours], id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));
        assert_eq!(place_above(&[ours], id_of(host)), Ok(()), "already there");

        order(host, HWND_TOP);
        assert_ne!(above(host), Some(own), "the raised host is over ours");
        assert_eq!(place_above(&[ours], id_of(host)), Ok(()));
        assert_eq!(above(host), Some(own));

        order(own, HWND_TOPMOST);
        assert_eq!(band(own), Some(Topmost));
        order(host, HWND_TOP);
        assert_eq!(place_above(&[ours], id_of(host)), Ok(()));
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

    /// Two of ours, front to back. Mutations: stop once the one nearest the host is there; order the
    /// front one alone; take them the wrong way round.
    #[test]
    fn a_pair_of_ours_goes_above_the_host_in_its_own_order_and_back_after_a_raise() {
        let _alone = alone();
        let [host, front, back] = [(); 3].map(|()| window());
        let ours = [front, back].map(|window| window.0.expose_provenance());
        let there = || {
            [above(host), above(back)] == [Some(back), Some(front)]
                && [front, back].map(band) == [Some(Ordinary); 2]
        };
        let check = |what: &str| {
            assert!(!there(), "{what}: not there yet");
            assert_eq!(place_above(&ours, id_of(host)), Ok(()), "{what}");
            assert!(there(), "{what}");
            assert_eq!(place_above(&ours, id_of(host)), Ok(()), "{what}: again");
            assert!(there(), "{what}: again");
        };
        order(front, HWND_BOTTOM);
        order(back, HWND_BOTTOM);
        check("from the bottom");
        order(host, HWND_TOP);
        check("the host raised over both");
        order(front, back);
        check("the back one in front");
        order(front, HWND_TOPMOST);
        check("the front one always on top");
        order(front, HWND_BOTTOM);
        check("the front one under the host");
        for window in [host, front, back] {
            // SAFETY: destroys this thread's own test window.
            unsafe { DestroyWindow(window) }.expect("a test window is destroyed");
        }
    }

    /// A host that is gone, a handle that is another thread's window by now, or a window that
    /// isn't ours: each fails before anything is ordered, so ours stays where it was.
    /// Mutations: order before checking the host; take any live host handle as the host; order another
    /// thread's window.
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
            place_above(&[ours], gone),
            Err(AboveError),
            "a host that is gone"
        );
        assert_eq!(above(own), Some(other), "ours didn't move");
        assert_eq!(band(host), None, "a window that is gone has no band");
        let mut another = id_of(other);
        another.thread += 1;
        assert_eq!(
            place_above(&[ours], another),
            Err(AboveError),
            "the handle is another thread's window now"
        );
        assert_eq!(above(own), Some(other), "ours didn't move");
        assert_eq!(
            place_above(&[0], id_of(other)),
            Err(AboveError),
            "no window of ours"
        );
        assert_eq!(place_above(&[], id_of(other)), Err(AboveError), "none");
        order(own, other);
        assert_eq!(
            place_above(&[ours, 0], id_of(other)),
            Err(AboveError),
            "one of the two isn't ours"
        );
        assert_eq!(above(own), Some(other), "neither moved");

        let (made, theirs) = mpsc::channel();
        std::thread::scope(|threads| {
            let (stay, over) = mpsc::channel::<()>();
            threads.spawn(move || {
                let window = window();
                made.send(window.0.expose_provenance())
                    .expect("the test waits for it");
                // It answers what it is sent meanwhile, as an app's window does.
                while over.try_recv() == Err(TryRecvError::Empty) {
                    let mut message = MSG::default();
                    // SAFETY: `message` is writable for the call, which reads this thread's queue.
                    let _posted = unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) };
                    std::thread::sleep(Duration::from_millis(1));
                }
                // SAFETY: destroys this thread's own test window.
                unsafe { DestroyWindow(window) }.expect("a test window is destroyed");
            });
            let theirs = theirs.recv().expect("another thread's window");
            assert_eq!(
                place_above(&[theirs], id_of(other)),
                Err(AboveError),
                "another thread's window"
            );
            drop(stay);
        });
        for window in [other, own] {
            // SAFETY: destroys this thread's own test window.
            unsafe { DestroyWindow(window) }.expect("a test window is destroyed");
        }
    }
}
