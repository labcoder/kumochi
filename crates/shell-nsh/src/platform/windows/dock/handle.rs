//! The handle on a seated Kumo: a proxy like the dock's, as big as his body, between his own
//! click-through window and the app's window he sits on. It takes the press and nothing else, and the
//! dock's proxy holds the pointer from the grant on. How it works: docs/development/kumo.md, "The
//! seat".

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use kumochi_shell_core::platform::host::{HostId, place_above};
use kumochi_shell_core::platform::presence::{self, HoverBoundary, Proxy, WindowError};
use kumochi_shell_core::presence::geometry::peek::{body_bounds, body_span};
use kumochi_shell_core::presence::line::machine::ROW_SPANS;
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{WM_CLOSE, WM_MOUSEFIRST, WM_MOUSELAST};

use super::super::capture;
use super::Pointer;
use super::binding::{self, Kind};
use crate::platform::shell::seat::Perched;

/// Its window class's own name.
const NAME: &str = "kumo-handle";

struct Handle {
    proxy: Proxy,
    destroyed: Rc<Cell<bool>>,
}

thread_local! {
    static HANDLE: RefCell<Option<Handle>> = const { RefCell::new(None) };
    /// How he sits under it while it is shown: what a press on it takes.
    static SEAT: Cell<Option<Perched>> = const { Cell::new(None) };
    /// The pointer is over it, and its leaving will be told.
    static OVER: HoverBoundary = HoverBoundary::default();
    /// The dock's pointer a message on it last went to, which holds a press that waits, and which a
    /// dock turn doesn't hold up.
    static PRESSED: RefCell<Weak<Pointer>> = const { RefCell::new(Weak::new()) };
}

/// Its window, while that is on the screen.
pub(in crate::platform::windows) fn shown() -> Option<HWND> {
    let hwnd = HANDLE.with_borrow(|handle| {
        let handle = handle.as_ref().filter(|handle| !handle.destroyed.get())?;
        Some(handle.proxy.hwnd())
    })?;
    presence::shown(hwnd).then_some(hwnd)
}

/// Takes it off the screen, with a press on it that no grant has answered, and leaves one that
/// Windows won't hide no pixel to press. Whether no press can land on it.
pub(in crate::platform::windows) fn retire() -> bool {
    SEAT.set(None);
    let pressed = PRESSED.with_borrow_mut(std::mem::take).upgrade();
    if let Some(pointer) = pressed {
        pointer.drop_handle();
    }
    if shown().is_none() {
        return true;
    }
    OVER.with(HoverBoundary::reset);
    HANDLE.with_borrow_mut(|handle| {
        handle.as_mut().is_none_or(|Handle { proxy, .. }| {
            let hwnd = proxy.hwnd();
            (proxy.hide().is_ok() && !presence::shown(hwnd))
                || binding::bounds(hwnd).is_some_and(|frame| {
                    let none = |_| [None; ROW_SPANS];
                    proxy.replace_mask(frame, none).is_ok()
                })
        })
    })
}

/// Puts it under his window as `grip` has him sit, or takes it away; whether his window is still
/// directly above the host's, and no press can land where he isn't.
pub(super) fn grip(grip: Option<(HostId, Perched)>) -> bool {
    let Some((host, seat)) = grip.filter(|_| !capture::kumo_covered()) else {
        return retire();
    };
    let own = binding::witnessed(Kind::Kumo)
        .filter(|(kumo, _)| presence::shown(*kumo))
        .map(|(kumo, _)| kumo.0.expose_provenance());
    if own.and_then(|own| put(own, host, seat)).is_some() {
        SEAT.set(Some(seat));
        return true;
    }
    retire() && own.is_some_and(|own| place_above(&[own], host).is_ok())
}

/// Moves it to him, orders the two and shows it: none unless all of that is so.
fn put(own: usize, host: HostId, seat: Perched) -> Option<()> {
    let frame = body_bounds(seat.body);
    let hwnd = HANDLE.with_borrow_mut(|handle| {
        if handle.as_ref().is_none_or(|handle| handle.destroyed.get()) {
            *handle = Handle::new([frame[2], frame[3]]).ok();
        }
        let handle = handle.as_mut()?;
        handle.reshape(frame, seat).ok()?;
        Some(handle.proxy.hwnd())
    })?;
    let pair = [own, hwnd.0.expose_provenance()];
    place_above(&pair, host).ok()?;
    if !presence::shown(hwnd) {
        HANDLE.with_borrow_mut(|handle| handle.as_mut()?.proxy.show_in_place().ok())?;
    }
    (presence::shown(hwnd) && binding::bounds(hwnd) == Some(frame)).then_some(())
}

impl Handle {
    fn new(size: [i32; 2]) -> Result<Self, WindowError> {
        let destroyed = Rc::new(Cell::new(false));
        let messages: presence::Messages = Box::new(|hwnd, message, wparam, lparam| {
            if message == WM_CLOSE {
                return Some(LRESULT(0));
            }
            if !(WM_MOUSEFIRST..=WM_MOUSELAST).contains(&message) && message != WM_MOUSELEAVE {
                return None;
            }
            if let Some((pointer, _)) = super::dock_pointer() {
                PRESSED.set(Rc::downgrade(&pointer));
                OVER.with(|over| pointer.handle(hwnd, message, (wparam, lparam), SEAT.get(), over));
            }
            // It passes nothing on: the app under it is not what was pressed.
            Some(LRESULT(0))
        });
        let reports = super::CLEANUPS.with_borrow(Clone::clone);
        let report = move |failure| {
            if let Some(route) = &reports {
                route.try_send(failure).ok();
            }
        };
        let proxy = Proxy::named(NAME, size, Rc::clone(&destroyed), messages, report)?;
        Ok(Self { proxy, destroyed })
    }

    fn reshape(&mut self, frame: [i32; 4], seat: Perched) -> Result<(), WindowError> {
        let spans = |y| {
            let mut rows = [None; ROW_SPANS];
            rows[0] = body_span(seat.body, y);
            rows
        };
        match self.proxy.reshape(frame, spans) {
            Err(WindowError::MaskSize) => self.proxy.replace_mask(frame, spans).map(drop),
            other => other.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::exclusion::machine::Slot;
    use kumochi_shell_core::presence::kumo::Body;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Shell::SetWindowSubclass;
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GetWindow, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };

    use super::super::super::binding::tests::{Window, kumo_under};
    use super::*;
    use crate::platform::capture::{Op, Reply};

    fn over(window: HWND) -> Option<HWND> {
        // SAFETY: a read of the z-order above a live test window.
        unsafe { GetWindow(window, GW_HWNDPREV) }.ok()
    }

    fn id(window: HWND) -> HostId {
        HostId {
            window: window.0.expose_provenance(),
            // SAFETY: a plain read of this process's id.
            process: unsafe { GetCurrentProcessId() },
            // SAFETY: a plain read of the calling thread's id.
            thread: unsafe { GetCurrentThreadId() },
        }
    }

    fn seat(x: f64) -> Perched {
        let body = Body {
            floor: [x, 200.0],
            width: 32.0,
        };
        Perched { revision: 1, body }
    }

    /// Mutations: leave it over his window; leave it where he was; show it always on top; leave it up
    /// when he goes; show it under a capture; keep it away once that is over.
    #[test]
    fn the_handle_is_right_under_his_window_only_while_he_can_be_taken() {
        let _turn = super::super::tests::turn();
        let (host, kumo) = (Window::top_level(), Window::shown());
        let _marker = kumo_under(kumo.0);
        let there = |x: f64| {
            let handle = shown().expect("shown");
            assert_eq!([over(host.0), over(handle)], [Some(handle), Some(kumo.0)]);
            assert_eq!(binding::bounds(handle), Some(body_bounds(seat(x).body)));
            assert!(!presence::shown_topmost(handle));
        };
        for x in [300.0, 340.0] {
            assert!(grip(Some((id(host.0), seat(x)))));
            there(x);
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: raises this thread's own hidden test window.
        unsafe { SetWindowPos(host.0, Some(HWND_TOP), 0, 0, 0, 0, flags) }.expect("raised");
        assert!(binding::stand_kumo(Some(id(host.0))));
        there(340.0);

        assert!(grip(None));
        assert_eq!(shown(), None);
        assert!(grip(Some((id(host.0), seat(300.0)))));
        there(300.0);
        let Reply::Read(held @ Some(_)) = capture::answer(Slot::Kumo, Op::Snapshot, None) else {
            panic!("his window's receipt");
        };
        assert_eq!(capture::answer(Slot::Kumo, Op::Exclude, held), Reply::Done);
        assert_eq!(shown(), None);
        assert!(grip(Some((id(host.0), seat(340.0)))));
        assert_eq!(shown(), None, "a capture may see it");
        assert_eq!(capture::answer(Slot::Kumo, Op::Restore, held), Reply::Done);
        assert!(grip(Some((id(host.0), seat(340.0)))));
        there(340.0);
        // Its class is one per process, like the dock's.
        HANDLE.take();
    }

    /// Mutations: leave the handle up as his window is hidden or no longer found, or a press on it
    /// waiting; put it up under a hidden one; lift him by that press once another window has his
    /// place; hold him for a seat he has left.
    #[test]
    fn the_handle_and_a_press_on_it_go_with_his_window() {
        use super::super::DOCK;
        use super::super::pointer::tests::{open_proxy, uncaptured};
        use crate::platform::shell::NativeEvent;
        use crate::platform::shell::pointer::PullInput;
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_LBUTTONDOWN};

        let _turn = super::super::tests::turn();
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let (dock, _) = open_proxy();
        let (pointer, proxy) = (Rc::clone(&dock.pointer), dock.proxy.hwnd());
        DOCK.set(Some(dock));
        let host = Window::top_level();
        let grip = || grip(Some((id(host.0), seat(300.0))));
        let at = LPARAM(32 | (22 << 16));
        let press = || {
            let handle = shown().expect("shown");
            // SAFETY: a press on this thread's own live window, handled before the call returns.
            unsafe { SendMessageW(handle, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(at)) };
            let Ok(NativeEvent::GrabKumo(press, ..)) = told.try_recv() else {
                panic!("the handle asks");
            };
            *press.upgrade().expect("still down")
        };
        for way in ["hidden", "destroyed", "not found"] {
            let kumo = Window::shown();
            let marker = kumo_under(kumo.0);
            assert!(grip());
            let stamp = press();

            // A dock turn holds the dock out of its place meanwhile.
            let turned = DOCK.take();
            match way {
                "hidden" => {
                    binding::hide_kumo();
                    assert_eq!(shown(), None, "with his window");
                    assert!(!grip(), "under a hidden window");
                }
                "destroyed" => drop(kumo),
                _ => drop(marker),
            }
            DOCK.set(turned);
            assert_eq!(shown(), None, "{way}");
            let ended = told.try_recv();
            assert!(matches!(ended, Ok(NativeEvent::Pull(id, PullInput::Aborted)) if id == stamp));
            if way != "not found" {
                continue;
            }
            let another = Window::shown();
            let _marker = kumo_under(another.0);
            assert!(grip());
            pointer.grant_pull(proxy, stamp);
            assert!(told.try_recv().is_err(), "it is over");
            assert!(shown().is_some(), "and he sits still");
            uncaptured(&pointer);
        }

        // The handle is up and the press still waits, but nobody is seated.
        let kumo = Window::shown();
        let _marker = kumo_under(kumo.0);
        assert!(grip());
        let stamp = press();
        pointer.grant_pull(proxy, stamp);
        // Dropped here even if a check fails, the handle first: at the thread's end it is too late.
        let _dock = DOCK.take();
        let _handle = HANDLE.take();
        let ended = told.try_recv();
        assert!(matches!(ended, Ok(NativeEvent::Pull(id, PullInput::Aborted)) if id == stamp));
        uncaptured(&pointer);
    }

    /// Keeps its window on the screen, as a system that refuses to hide it would.
    extern "system" fn unhidden(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        use windows::Win32::UI::Shell::DefSubclassProc;
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_HIDEWINDOW, WINDOWPOS, WM_WINDOWPOSCHANGING,
        };

        if message == WM_WINDOWPOSCHANGING {
            let address = lparam.0.cast_unsigned();
            let place = std::ptr::with_exposed_provenance_mut::<WINDOWPOS>(address);
            // SAFETY: Windows passes this message a WINDOWPOS the procedure may change.
            unsafe { (*place).flags.0 &= !SWP_HIDEWINDOW.0 };
        }
        // SAFETY: forwarding the message as Windows gave it to this live subclass.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// Mutations: take the whole box around him; let a press on him through; leave the handle's
    /// pixels up once he can't be taken, or where it won't hide; call one that won't hide hidden.
    #[test]
    fn a_press_on_his_body_is_the_handle_s_and_one_beside_it_is_the_app_s() {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;

        super::super::tests::on_private_desktop(|| {
            let app = Window::pressable([200, 100, 200, 200]);
            let kumo = Window::shown();
            let _marker = kumo_under(kumo.0);
            let on_him = [(300, 183), (300, 190), (288, 195), (312, 195)];
            let beside = [(288, 183), (312, 183), (270, 190), (330, 190), (300, 175)];
            // SAFETY: a hit test on the private desktop, without moving the pointer.
            let hit = |(x, y)| unsafe { WindowFromPoint(POINT { x, y }) };
            let pressed = || (on_him.map(hit), beside.map(hit));
            assert_eq!(pressed(), ([app.0; 4], [app.0; 5]), "before he sits there");
            assert!(grip(Some((id(app.0), seat(300.0)))));
            let handle = shown().expect("shown");
            assert_eq!(pressed(), ([handle; 4], [app.0; 5]));
            assert!(grip(None));
            assert_eq!(pressed(), ([app.0; 4], [app.0; 5]), "once he is off it");

            assert!(grip(Some((id(app.0), seat(300.0)))));
            // SAFETY: a subclass on this thread's own window, which goes with it.
            let stuck = unsafe { SetWindowSubclass(handle, Some(unhidden), 1, 0) };
            assert!(stuck.as_bool());
            assert_eq!(pressed().0, [handle; 4]);
            assert!(retire());
            assert_eq!(pressed(), ([app.0; 4], [app.0; 5]), "nothing to press");
            assert_eq!(shown(), Some(handle));
            let Reply::Read(held @ Some(_)) = capture::answer(Slot::Kumo, Op::Snapshot, None)
            else {
                panic!("his window's receipt");
            };
            let refused = capture::answer(Slot::Kumo, Op::Exclude, held);
            assert_eq!(refused, Reply::Failed, "a capture may see it");
            assert_eq!(capture::answer(Slot::Kumo, Op::Restore, held), Reply::Done);
            assert!(grip(Some((id(app.0), seat(300.0)))));
            assert_eq!(pressed(), ([handle; 4], [app.0; 5]), "and back");
            // The desktop closes only with no window left on it.
            HANDLE.take();
        });
    }
}
