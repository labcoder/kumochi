//! The handle on a seated Kumo: a clear panel as big as his body, between his own click-through
//! window and the app's window he sits on. Only his body has pixels, a shade no eye sees, so a press
//! beside him reaches the app. How it works: docs/development/kumo.md, "The seat".

use std::cell::Cell;

use kumochi_shell_core::platform::host::HostId;

use super::pointer;
#[cfg(not(test))]
use super::pointer::native::handle as native;
use crate::platform::shell::seat::Perched;

thread_local! {
    /// How he sits under it while it can take a press: what a press on it takes.
    static SEAT: Cell<Option<Perched>> = const { Cell::new(None) };
}

pub(super) fn seat() -> Option<Perched> {
    SEAT.get()
}

/// Its window number, while a press can land on it.
pub(super) fn shown() -> Option<usize> {
    SEAT.get().and_then(|_| native::number())
}

/// Puts our windows `own`, front to back, directly above `host`'s; whether they are seen there. An
/// order that has to be made takes the handle's pixels first: it may not come up before him.
pub(super) fn stack(own: &[usize], host: HostId) -> bool {
    if native::stands(own, host) {
        return true;
    }
    native::clear();
    native::order(own, host) && native::stands(own, host)
}

/// Puts it under his window as `grip` has him sit, or takes it away; whether his window is still
/// directly above the host's, and this one is where it belongs.
pub(super) fn grip(grip: Option<(HostId, Perched)>) -> bool {
    let Some((host, seat)) = grip else {
        return retire();
    };
    let own = native::kumo();
    if own.is_some_and(|own| put(own, host, seat)) {
        SEAT.set(Some(seat));
        return true;
    }
    retire() && own.is_some_and(|own| stack(&[own], host))
}

/// Moves it to him, clear until the two are confirmed in order above the host's window. That is read
/// before the move if it can be: right after one the system answers only once it has drawn that.
fn put(own: usize, host: HostId, seat: Perched) -> bool {
    let there = shown().is_some_and(|number| native::stands(&[own, number], host));
    native::ready(seat.body)
        .is_some_and(|number| (there || stack(&[own, number], host)) && native::paint(seat.body))
}

/// Ends a press on it that no grant has answered and takes it off the screen; whether it's gone.
/// `AppKit` sends a drag to the window that was pressed, so one he is pulled by stays until that is
/// over, with no pixel to press.
pub(super) fn retire() -> bool {
    SEAT.set(None);
    pointer::drop_handle();
    if pointer::pulls_off_a_seat() {
        native::clear();
        return false;
    }
    native::hide()
}

/// Without `AppKit`: a panel that goes where it is told, unless the test has the system refuse.
#[cfg(test)]
pub(super) mod native {
    use std::cell::Cell;

    use kumochi_shell_core::platform::host::HostId;
    use kumochi_shell_core::presence::kumo::Body;

    pub(super) const KUMO: usize = 1;
    pub(super) const HANDLE: usize = 2;

    thread_local! {
        /// The windows last ordered above the host's, front to back.
        pub(super) static ORDERED: Cell<Option<(usize, Option<usize>)>> = const { Cell::new(None) };
        /// Those that stand there; none once the host comes forward.
        pub(super) static STANDING: Cell<Option<(usize, Option<usize>)>> = const { Cell::new(None) };
        /// The system says yes to an order of this many windows or more and leaves them be.
        pub(super) static IGNORED: Cell<usize> = const { Cell::new(usize::MAX) };
        pub(in crate::platform::macos) static BODY: Cell<Option<Body>> = const { Cell::new(None) };
        pub(in crate::platform::macos) static UP: Cell<bool> = const { Cell::new(false) };
        /// His window is on screen.
        pub(super) static PICTURE: Cell<bool> = const { Cell::new(true) };
    }

    pub(super) fn number() -> Option<usize> {
        UP.get().then_some(HANDLE)
    }

    pub(super) fn kumo() -> Option<usize> {
        PICTURE.get().then_some(KUMO)
    }

    pub(super) fn ready(body: Body) -> Option<usize> {
        if BODY.get() != Some(body) {
            clear();
        }
        PICTURE.get().then_some(HANDLE)
    }

    pub(super) fn order(own: &[usize], _: HostId) -> bool {
        assert_eq!(BODY.get(), None, "nothing to press before he is seen there");
        let own = (own[0], own.get(1).copied());
        UP.set(UP.get() || own.1.is_some());
        ORDERED.set(Some(own));
        if 1 + usize::from(own.1.is_some()) < IGNORED.get() {
            STANDING.set(Some(own));
        }
        true
    }

    pub(super) fn stands(own: &[usize], _: HostId) -> bool {
        STANDING.get() == Some((own[0], own.get(1).copied()))
    }

    pub(super) fn paint(body: Body) -> bool {
        BODY.set(Some(body));
        true
    }

    pub(super) fn clear() {
        BODY.set(None);
    }

    pub(super) fn hide() -> bool {
        clear();
        STANDING.set(STANDING.get().map(|(own, _)| (own, None)));
        UP.set(false);
        true
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::kumo::Body;

    use super::native::{BODY, HANDLE, IGNORED, KUMO, ORDERED, PICTURE, STANDING, UP};
    use super::*;

    const HOST: HostId = HostId {
        window: 9,
        process: 8,
        thread: 0,
    };

    fn sat(x: f64) -> Perched {
        let body = Body {
            floor: [x, 200.0],
            width: 32.0,
        };
        Perched { revision: 1, body }
    }

    /// Mutations: give it pixels before the pair is confirmed, or keep them as the two are ordered
    /// again or once they can't be; say he is above his host when nobody sees him there; put it under
    /// a window that isn't on the screen; order the two again for each place he follows his host to;
    /// leave it up with no seat.
    #[test]
    fn the_handle_has_pixels_only_under_a_kumo_confirmed_above_his_host() {
        let up = || (UP.get(), BODY.get(), shown());
        let gone = (false, None, None);
        let (alone, pair) = ((KUMO, None), (KUMO, Some(HANDLE)));
        for (x, ordered) in [(300.0, Some(pair)), (340.0, None)] {
            assert!(grip(Some((HOST, sat(x)))));
            assert_eq!(ORDERED.take(), ordered);
            assert_eq!(up(), (true, Some(sat(x).body), Some(HANDLE)));
        }
        let seat = Some((HOST, sat(340.0)));
        STANDING.set(None);
        assert!(stack(&[KUMO, HANDLE], HOST), "the host came forward");
        assert_eq!((ORDERED.take(), BODY.get()), (Some(pair), None));
        for ordered in [None, Some(pair)] {
            assert!(grip(seat));
            assert_eq!(ORDERED.take(), ordered);
            assert_eq!(up(), (true, Some(sat(340.0).body), Some(HANDLE)));
            STANDING.set(None);
        }

        for (ignored, kept) in [(2, true), (1, false)] {
            STANDING.set(None);
            IGNORED.set(ignored);
            assert_eq!(grip(seat), kept, "he keeps his seat only where he is seen");
            assert_eq!(ORDERED.take(), Some(alone));
            assert_eq!(up(), gone);
        }

        IGNORED.set(usize::MAX);
        PICTURE.set(false);
        assert!(!grip(seat));
        assert_eq!((ORDERED.take(), up()), (None, gone));

        PICTURE.set(true);
        assert!(grip(seat));
        assert!(grip(None));
        assert_eq!(up(), gone);
    }
}
