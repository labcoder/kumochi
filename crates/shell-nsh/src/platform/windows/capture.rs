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
    use std::iter;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use nsh_core::element::{Root, input};
    use nsh_core::prelude::{
        IntoElement, ParentElement, Styled, component, overlay, point, px, signal, spawn, view,
        when,
    };
    use nsh_platform_windows::{App, AppOptions, AppView};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, DispatchMessageW, EndMenu, FindWindowExW,
        GW_OWNER, GetClassNameW, GetWindow, GetWindowDisplayAffinity, GetWindowThreadProcessId,
        IsIconic, KillTimer, MF_STRING, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
        SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SetTimer, ShowWindow, TPM_RETURNCMD, TrackPopupMenuEx,
        WDA_EXCLUDEFROMCAPTURE, WM_CHAR,
    };
    use windows::core::{PCWSTR, w};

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

    /// This thread's top-level windows of `class`, or of any when it is null.
    fn windows(class: PCWSTR) -> Vec<HWND> {
        let next = |after| {
            // SAFETY: a search among the system's top-level windows by class.
            unsafe { FindWindowExW(None, after, class, PCWSTR::null()) }.ok()
        };
        // SAFETY: a plain read of the calling thread's id.
        let thread = unsafe { GetCurrentThreadId() };
        iter::successors(next(None), |after| next(Some(*after)))
            // SAFETY: a read of the window's thread.
            .filter(|window| unsafe { GetWindowThreadProcessId(*window, None) } == thread)
            .collect()
    }

    /// The shown windows of `class` on this thread.
    fn showing(class: PCWSTR) -> Vec<HWND> {
        let mut windows = windows(class);
        windows.retain(|window| presence::shown(*window));
        windows
    }

    /// Dispatches the messages this thread has.
    fn pump() {
        let mut message = MSG::default();
        // SAFETY: takes this thread's own messages into a local.
        while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: the message just taken.
            unsafe { DispatchMessageW(&raw const message) };
        }
    }

    /// Covers the panel as a capture does, or `None` when a window refused.
    fn cover() -> Option<Held> {
        let Reply::Read(held) = answer(Slot::Text, Op::Snapshot, None) else {
            return None;
        };
        (answer(Slot::Text, Op::Exclude, held) == Reply::Done).then_some(held)?
    }

    /// Windows and the input method keep windows of their own for a text field, owned by the
    /// field's window: all are covered, whether they were there before the capture or came under
    /// it, and typing goes on. Mutation: destroy one that comes under it.
    #[test]
    fn a_focused_fields_input_method_windows_are_covered_and_typing_goes_on() {
        static TYPED: AtomicUsize = AtomicUsize::new(0);

        #[component]
        fn Field() -> impl IntoElement {
            input()
                .auto_focus(true)
                .w(px(200.0))
                .h(px(30.0))
                .on_change(|_: &str| {
                    TYPED.fetch_add(1, Ordering::SeqCst);
                })
        }

        fn types(panel: HWND) {
            let (before, end) = (
                TYPED.load(Ordering::SeqCst),
                Instant::now() + Duration::from_secs(10),
            );
            while TYPED.load(Ordering::SeqCst) == before {
                assert!(Instant::now() < end, "a letter reaches the field");
                // SAFETY: a letter for this test's own window.
                unsafe { PostMessageW(Some(panel), WM_CHAR, WPARAM(0x61), LPARAM(1)) }
                    .expect("posted");
                pump();
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn owned(panel: HWND) -> Vec<(HWND, String)> {
            windows(PCWSTR::null())
                .into_iter()
                // SAFETY: a read of the window's owner; none when it has none.
                .filter(|window| unsafe { GetWindow(*window, GW_OWNER) }.ok() == Some(panel))
                .map(|window| {
                    let mut name = [0; 64];
                    // SAFETY: a read of the class into a local.
                    let read = unsafe { GetClassNameW(window, &mut name) };
                    let read = usize::try_from(read).expect("a length");
                    (window, String::from_utf16_lossy(&name[..read]))
                })
                .collect()
        }

        // Each on a thread of its own, since these windows are made once for a thread.
        for focused_first in [true, false] {
            let run = move || {
                let view = AppView::new(None, AppOptions::default()).expect("a window");
                let panel = view.hwnd();
                let _marker = panel_under(panel);
                // SAFETY: shows and activates this test's own window.
                let _was_visible = unsafe { ShowWindow(panel, SW_SHOWNORMAL) };
                let focus = || {
                    view.load(App::Rust(Root::new::<Field>(|| ())));
                    // SAFETY: the focus goes to this thread's own window.
                    unsafe { SetFocus(Some(panel)) }.ok();
                    types(panel);
                };
                if focused_first {
                    focus();
                }
                let there = owned(panel);
                let held = cover();
                if !focused_first {
                    focus();
                }
                let answered: Vec<_> = owned(panel)
                    .into_iter()
                    .map(|(window, class)| {
                        let came = !there.iter().any(|(before, _)| *before == window);
                        (class, came, affinity(window))
                    })
                    .collect();
                eprintln!(
                    "focused first: {focused_first}; class, came under it, affinity: {answered:?}"
                );
                assert!(held.is_some(), "a window refused: {answered:?}");
                assert!(answered.iter().any(|(class, ..)| class == "IME"));
                assert!(
                    (answered.iter()).all(|(.., affinity)| *affinity == WDA_EXCLUDEFROMCAPTURE.0),
                    "{answered:?}"
                );
                types(panel);
                assert_eq!(answer(Slot::Text, Op::Restore, held), Reply::Done);
                assert!((owned(panel).iter()).all(|(window, _)| affinity(*window) == 0));
                types(panel);
                view.stop();
            };
            std::thread::spawn(run).join().expect("the run passes");
        }
    }

    /// `NativeShell` shows a tip, and the whole of a cut-off text, in a popup of its own that the
    /// panel's window owns. Mutations: cover the panel's window alone; put it alone back.
    #[test]
    fn a_tip_open_before_a_capture_or_opened_under_it_stays_out_of_it() {
        /// Asks the engine's thread for the second tip.
        static ASKED: OnceLock<async_channel::Receiver<()>> = OnceLock::new();

        #[component]
        fn Tips() -> impl IntoElement {
            let tip = |top: f32| {
                overlay()
                    .anchor_point(move || point(px(10.0), px(top)))
                    .child(view().w(px(40.0)).h(px(20.0)))
            };
            let another = signal(false);
            spawn(async move {
                if let Some(asked) = ASKED.get()
                    && asked.recv().await.is_ok()
                {
                    another.set(true);
                }
            });
            view()
                .size_full()
                .child(tip(10.0))
                .child(when(move || another.get(), move || tip(60.0)))
        }

        let panel = AppView::new(None, AppOptions::default()).expect("a window");
        let (ask, asked) = async_channel::bounded(1);
        assert!(ASKED.set(asked).is_ok(), "asked once");
        panel.load(App::Rust(Root::new::<Tips>(|| ())));
        // SAFETY: shows this test's own window without activating it.
        let _was_visible = unsafe { ShowWindow(panel.hwnd(), SW_SHOWNOACTIVATE) };
        let marker = panel_under(panel.hwnd());
        let tips = |count: usize| {
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                pump();
                let tips = showing(w!("NshPopup"));
                if tips.len() == count {
                    return tips;
                }
                assert!(Instant::now() < end, "{} of {count} tips show", tips.len());
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let affinities = |tips: &[HWND]| -> Vec<u32> {
            iter::once(panel.hwnd())
                .chain(tips.iter().copied())
                .map(affinity)
                .collect()
        };

        assert_eq!(affinities(&tips(1)), [0; 2]);
        let Reply::Read(Some(held)) = answer(Slot::Text, Op::Snapshot, None) else {
            panic!("the panel's receipt");
        };
        assert_eq!(answer(Slot::Text, Op::Exclude, Some(held)), Reply::Done);
        assert_eq!(affinities(&tips(1)), [WDA_EXCLUDEFROMCAPTURE.0; 2]);
        ask.try_send(()).expect("the second tip is asked for");
        let both = tips(2);
        assert_eq!(affinities(&both), [WDA_EXCLUDEFROMCAPTURE.0; 3]);
        assert_eq!(answer(Slot::Text, Op::Restore, Some(held)), Reply::Done);
        assert_eq!(affinities(&both), [0; 3]);
        drop(marker);
        panel.stop();
    }

    /// Mutations: cover the panel's window alone; miss a menu opened under the capture; leave the
    /// next menu covered after one that closed under it.
    #[test]
    fn a_menu_open_before_a_capture_or_opened_under_it_stays_out_of_it() {
        thread_local! {
            static LEFT: Cell<u32> = const { Cell::new(0) };
            static COVERED: Cell<Option<Held>> = const { Cell::new(None) };
            static CLOSES: Cell<bool> = const { Cell::new(false) };
            static SEEN: Cell<Option<(u32, u32, Reply, u32)>> = const { Cell::new(None) };
        }

        /// Runs inside the menu's own message loop, as the shell's asks do.
        extern "system" fn asked(owner: HWND, _: u32, timer: usize, _: u32) {
            let menu = showing(w!("#32768")).first().copied();
            LEFT.set(LEFT.get() - 1);
            if menu.is_none() && LEFT.get() > 0 {
                return;
            }
            if let Some(menu) = menu
                && !CLOSES.take()
            {
                let before = affinity(menu);
                let held = COVERED.take().or_else(cover);
                let under = affinity(menu);
                let restored = answer(Slot::Text, Op::Restore, held);
                SEEN.set(Some((before, under, restored, affinity(menu))));
            }
            // SAFETY: this test's own timer.
            unsafe { KillTimer(Some(owner), timer) }.ok();
            // SAFETY: ends the menu this thread shows.
            unsafe { EndMenu() }.ok();
        }

        let panel = Window::pressable([0, 0, 1, 1]);
        let _marker = panel_under(panel.0);
        // SAFETY: an empty menu, destroyed below.
        let menu = unsafe { CreatePopupMenu() }.expect("a menu");
        // SAFETY: the live menu and a static label.
        unsafe { AppendMenuW(menu, MF_STRING, 1, w!("Copy")) }.expect("an item");
        let open = || {
            LEFT.set(500);
            // SAFETY: a timer of this thread's own window; its callback lives for the program.
            let timer = unsafe { SetTimer(Some(panel.0), 1, 10, Some(asked)) };
            assert_ne!(timer, 0, "a timer");
            // SAFETY: the live menu over this thread's own window, until the timer ends it.
            let _picked = unsafe { TrackPopupMenuEx(menu, TPM_RETURNCMD.0, 0, 0, panel.0, None) };
            SEEN.take()
        };
        let excluded = WDA_EXCLUDEFROMCAPTURE.0;
        assert_eq!(open(), Some((0, excluded, Reply::Done, 0)), "open before");
        COVERED.set(Some(cover().expect("the panel is covered")));
        let under = open();
        assert_eq!(under, Some((excluded, excluded, Reply::Done, 0)), "under");
        let held = cover();
        CLOSES.set(true);
        assert_eq!(open(), None, "it closes under the capture");
        assert!(!CLOSES.get(), "and had opened");
        assert_eq!(answer(Slot::Text, Op::Restore, held), Reply::Done);
        assert_eq!(open(), Some((0, excluded, Reply::Done, 0)), "the next one");
        // SAFETY: the menu made above, no longer shown.
        unsafe { DestroyMenu(menu) }.expect("the test's own menu");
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
        use windows::Win32::System::Threading::GetCurrentProcessId;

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
