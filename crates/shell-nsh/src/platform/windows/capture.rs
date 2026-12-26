//! The capture exclusion's windows on the UI thread: the dock, proxy, panel, pop-out and Kumo, each
//! read at every ask with its destruction witness, and the affinity each receipt read, kept here
//! under the serial the engine holds. Every other slot has no window in this shell.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::platform::presence::{self, Affinity};
use kumochi_shell_core::presence::exclusion::machine::Slot;
use windows::Win32::Foundation::HWND;

use super::binding::{self, Kind};
use super::dock::{PROXY, handle};
use crate::platform::capture::{Held, Op, Reply};
use crate::platform::shell::seat;

/// The slots with windows here, in the order `HELD` keeps their receipts.
const SLOTS: [Slot; 5] = [
    Slot::Dock,
    Slot::Proxy,
    Slot::Text,
    Slot::Threads,
    Slot::Kumo,
];

thread_local! {
    /// Each window's receipt: its serial and the affinity it read.
    static HELD: RefCell<[Option<(u64, Affinity)>; SLOTS.len()]> = const { RefCell::new([const { None }; SLOTS.len()]) };
    /// The newest receipt's serial.
    static SERIAL: Cell<u64> = const { Cell::new(0) };
    /// The destruction witness of the Kumo window a capture has covered, from the ask to cover it
    /// until that is undone.
    static KUMO: RefCell<Option<Rc<Cell<bool>>>> = const { RefCell::new(None) };
}

/// Whether a capture has Kumo's window covered. Windows drops a window's affinity as it hides, so
/// one hidden meanwhile would show in the capture if it came back before that is over.
pub(super) fn kumo_covered() -> bool {
    KUMO.with_borrow(|covered| covered.as_ref().is_some_and(|destroyed| !destroyed.get()))
}

/// The window in `slot` with its destruction witness, read now.
fn window(slot: Slot) -> Option<(HWND, Rc<Cell<bool>>)> {
    match slot {
        Slot::Dock => binding::witnessed(Kind::Dock),
        Slot::Proxy => PROXY.with_borrow(Clone::clone),
        Slot::Text => binding::witnessed(Kind::Panel),
        Slot::Threads => binding::witnessed(Kind::Window),
        Slot::Kumo => binding::witnessed(Kind::Kumo),
        Slot::Status | Slot::Settings | Slot::Drawing | Slot::Onboarding => None,
    }
}

/// Applies `op` to `slot` with the receipt it carries and says what happened. A snapshot keeps
/// the affinity it read under a new serial; an exclude or restore acts only for the receipt the
/// slot holds now, and lets it go once it finds the window destroyed or its restore lands.
pub(super) fn answer(slot: Slot, op: Op, held: Option<Held>) -> Reply {
    let window = window(slot);
    let index = SLOTS.iter().position(|&own| own == slot);
    if op == Op::Snapshot {
        let (Some(index), Some((hwnd, witness))) = (index, window) else {
            return Reply::Read(None);
        };
        if slot == Slot::Threads && presence::shown(hwnd) {
            return Reply::Failed;
        }
        let Ok(affinity) = Affinity::snapshot(hwnd, witness) else {
            return Reply::Failed;
        };
        let life = SERIAL.get() + 1;
        SERIAL.set(life);
        HELD.with_borrow_mut(|held| held[index] = Some((life, affinity)));
        return Reply::Read(Some(Held { life }));
    }
    let Some(index) = index else {
        return Reply::Failed;
    };
    let current = HELD.with_borrow(|receipts| {
        let life = receipts[index]
            .as_ref()
            .map(|(life, _)| Held { life: *life });
        life.is_some() && life == held
    });
    // The handle on him has no slot: it is off the screen before his window is covered, and back
    // once that is over.
    if (slot, op, current) == (Slot::Kumo, Op::Exclude, true) {
        KUMO.set(window.as_ref().map(|(_, witness)| Rc::clone(witness)));
        if !handle::retire() || handle::shown().is_some() {
            return Reply::Failed;
        }
    }
    let (reply, over) = HELD.with_borrow_mut(|receipts| {
        let receipt = &mut receipts[index];
        let Some((_, affinity)) = receipt
            .as_ref()
            .filter(|(life, _)| held == Some(Held { life: *life }))
        else {
            return (Reply::Failed, false);
        };
        let reply = if affinity.gone() {
            Reply::Gone
        } else {
            let applied = window.and_then(|(hwnd, witness)| match op {
                Op::Exclude => affinity.exclude(hwnd, &witness).ok(),
                Op::Snapshot | Op::Restore => affinity.restore(hwnd, &witness).ok(),
            });
            if applied.is_none() {
                return (Reply::Failed, false);
            }
            Reply::Done
        };
        let over = reply == Reply::Gone || op == Op::Restore;
        if over {
            *receipt = None;
        }
        (reply, over)
    });
    // The end of a window that is gone says nothing of one that took its place.
    if over && slot == Slot::Kumo && KUMO.take().is_some() && reply == Reply::Done {
        seat::uncovered();
    }
    reply
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, IsIconic, WDA_EXCLUDEFROMCAPTURE,
    };

    use super::super::binding::tests::{Window, dock_under, panel_under};
    use super::*;

    /// `window`'s display affinity as Windows reads it back.
    fn affinity(window: HWND) -> u32 {
        let mut value = 0;
        // SAFETY: a read of this test's live window into a local.
        unsafe { GetWindowDisplayAffinity(window, &raw mut value) }.expect("readable");
        value
    }

    #[test]
    fn a_receipt_acts_only_for_its_own_life_and_restores_its_exact_prior() {
        let window = Window::top_level();
        PROXY.set(Some((window.0, Rc::default())));
        let Reply::Read(Some(held)) = answer(Slot::Proxy, Op::Snapshot, None) else {
            panic!("the proxy's receipt");
        };
        assert_eq!(answer(Slot::Proxy, Op::Exclude, Some(held)), Reply::Done);
        assert_eq!(affinity(window.0), WDA_EXCLUDEFROMCAPTURE.0);
        let another = Held {
            life: held.life + 1,
        };
        assert_eq!(
            answer(Slot::Proxy, Op::Restore, Some(another)),
            Reply::Failed
        );
        assert_eq!(
            affinity(window.0),
            WDA_EXCLUDEFROMCAPTURE.0,
            "another life restores nothing"
        );
        assert_eq!(answer(Slot::Proxy, Op::Restore, Some(held)), Reply::Done);
        assert_eq!(affinity(window.0), 0, "the exact prior");
        assert_eq!(
            answer(Slot::Proxy, Op::Restore, Some(held)),
            Reply::Failed,
            "a receipt restores once"
        );
        assert_eq!(answer(Slot::Threads, Op::Snapshot, None), Reply::Read(None));
        PROXY.set(None);
    }

    #[test]
    fn a_panel_destroyed_with_its_window_is_gone_for_its_own_receipt() {
        let parent = Window::top_level();
        let _marker = panel_under(parent.0);
        let Reply::Read(Some(held)) = answer(Slot::Text, Op::Snapshot, None) else {
            panic!("the panel's receipt");
        };
        assert_eq!(answer(Slot::Text, Op::Exclude, Some(held)), Reply::Done);
        drop(parent);
        assert_eq!(answer(Slot::Text, Op::Restore, Some(held)), Reply::Gone);
        assert_eq!(
            answer(Slot::Text, Op::Restore, Some(held)),
            Reply::Failed,
            "a gone receipt is let go"
        );
    }

    #[test]
    fn the_popout_binding_can_cover_a_minimized_window_without_touching_the_panel() {
        use super::super::binding::tests::window_under;

        let panel = Window::top_level();
        let window = Window::minimized();
        let _panel = panel_under(panel.0);
        let _window = window_under(window.0);
        // SAFETY: the hidden fixture's own live top-level window.
        assert!(unsafe { IsIconic(window.0) }.as_bool());
        let Reply::Read(Some(held)) = answer(Slot::Threads, Op::Snapshot, None) else {
            panic!("the minimized window has its own receipt");
        };
        assert_eq!(answer(Slot::Threads, Op::Exclude, Some(held)), Reply::Done);
        assert_eq!(affinity(window.0), WDA_EXCLUDEFROMCAPTURE.0);
        assert_eq!(affinity(panel.0), 0);
        assert_eq!(answer(Slot::Threads, Op::Restore, Some(held)), Reply::Done);
        assert_eq!(affinity(window.0), 0);
    }

    /// Windows drops the affinity of a window it hides. Mutations: show him again under the
    /// capture; leave him hidden once it is over; hold back one still on screen; cover the window
    /// that took his place under the old one's receipt.
    #[test]
    fn a_kumo_hidden_under_a_capture_shows_only_once_it_is_over_and_another_is_not_him() {
        use super::super::binding::tests::kumo_under;
        use super::super::binding::{hide_kumo, stand_kumo};
        use kumochi_shell_core::platform::host::HostId;
        use kumochi_shell_core::platform::presence::{shown, shown_topmost};
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};

        // Windows can leave him where he was when he is raised; he then goes right behind the dock.
        let dock = Window::shown_topmost();
        let _dock = dock_under(dock.0);
        let (first, second) = (Window::top_level(), Window::top_level());
        let under = Window::top_level();
        // SAFETY: a plain read of this process's id.
        let process = unsafe { GetCurrentProcessId() };
        // SAFETY: a plain read of the calling thread's id.
        let thread = unsafe { GetCurrentThreadId() };
        let host = HostId {
            window: under.0.0.expose_provenance(),
            process,
            thread,
        };
        let marker = kumo_under(first.0);
        assert!(stand_kumo(None));
        let Reply::Read(Some(held)) = answer(Slot::Kumo, Op::Snapshot, None) else {
            panic!("his window's receipt");
        };
        assert_eq!(answer(Slot::Kumo, Op::Exclude, Some(held)), Reply::Done);
        // Windows may refuse the order above a hidden host.
        let _above = stand_kumo(Some(host));
        assert!(!shown_topmost(first.0), "with an ordinary window");
        assert!(stand_kumo(None));
        assert!(shown_topmost(first.0), "still there, and raised");
        assert_eq!(affinity(first.0), WDA_EXCLUDEFROMCAPTURE.0);
        hide_kumo();
        assert!(stand_kumo(Some(host)));
        assert!(stand_kumo(None));
        assert!(!shown(first.0), "until the capture is over");
        assert_eq!(answer(Slot::Kumo, Op::Restore, Some(held)), Reply::Done);
        assert!(shown(first.0), "back by itself");
        assert_eq!(affinity(first.0), 0);

        let Reply::Read(Some(held)) = answer(Slot::Kumo, Op::Snapshot, None) else {
            panic!("his window's receipt");
        };
        drop(marker);
        assert_eq!(answer(Slot::Kumo, Op::Snapshot, None), Reply::Read(None));
        let _marker = kumo_under(second.0);
        assert_eq!(answer(Slot::Kumo, Op::Exclude, Some(held)), Reply::Gone);
        assert_eq!(affinity(second.0), 0);
    }

    #[test]
    fn a_dock_destroyed_with_its_window_is_gone_for_its_own_receipt() {
        let parent = Window::top_level();
        let _marker = dock_under(parent.0);
        let Reply::Read(Some(held)) = answer(Slot::Dock, Op::Snapshot, None) else {
            panic!("the dock's receipt");
        };
        drop(parent);
        assert_eq!(answer(Slot::Dock, Op::Restore, Some(held)), Reply::Gone);
    }
}
