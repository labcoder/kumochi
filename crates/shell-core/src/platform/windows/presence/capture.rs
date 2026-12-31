use std::cell::{Cell, RefCell};
use std::iter;
use std::ptr;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CWPSTRUCT, CallNextHookEx, DestroyWindow, EnumThreadWindows, GW_OWNER, GetClassNameW,
    GetWindow, GetWindowDisplayAffinity, GetWindowThreadProcessId, HC_ACTION, HHOOK, IsWindow,
    SetWindowDisplayAffinity, SetWindowsHookExW, UnhookWindowsHookEx, WDA_EXCLUDEFROMCAPTURE,
    WH_CALLWNDPROC, WINDOW_DISPLAY_AFFINITY, WM_CREATE, WM_WINDOWPOSCHANGING,
};
use windows::core::BOOL;

use super::{WindowError, os_code};

/// The class Windows gives its menus, `#32768`.
const MENU: [u16; 6] = [35, 51, 50, 55, 54, 56];

/// A window's display affinity before capture exclusion, and that of each window it owns (its open
/// tips, which Windows doesn't cover with it, nor its menus), with the destruction witness of the
/// window it was read from. A snapshot and an exclusion refuse a destroyed window; restoring a
/// destroyed snapshot does nothing and reports success. An exclusion, and a restore of a live
/// snapshot, refuse any witness but the snapshot's. None of them can tell whether a handle and a
/// witness belong to the same window: the caller reads both from that window's owner for every
/// call.
#[derive(Debug)]
pub struct Affinity {
    value: u32,
    owned: Vec<(HWND, u32)>,
    /// Covers what opens over the window, from its exclusion to its restore.
    opening: RefCell<Option<Opening>>,
    destroyed: Rc<Cell<bool>>,
}

impl Affinity {
    /// Reads the display affinity of `hwnd` and of each window it owns. `destroyed` must be that
    /// same window's destruction witness: its owner sets it when the window is destroyed.
    ///
    /// # Errors
    /// Refuses an invalid handle or a destroyed window, and fails when Windows can't read it.
    pub fn snapshot(hwnd: HWND, destroyed: Rc<Cell<bool>>) -> Result<Self, WindowError> {
        if hwnd.is_invalid() || destroyed.get() {
            return Err(WindowError::NotWin32);
        }
        let mut before = Vec::new();
        for window in owned(hwnd)?.into_iter().filter(|window| !menu(*window)) {
            match read(window) {
                Ok(value) => before.push((window, value)),
                Err(_) if closed(window) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Self {
            value: read(hwnd)?,
            owned: before,
            opening: RefCell::new(None),
            destroyed,
        })
    }

    /// Whether the window this was read from has been destroyed.
    pub fn gone(&self) -> bool {
        self.destroyed.get()
    }

    /// Keeps `hwnd` and every window it owns out of capture, and each one that opens over it
    /// until [`Affinity::restore`]. `life` must be that same window's current destruction witness,
    /// read on its UI thread for this call.
    ///
    /// # Errors
    /// Refuses a destroyed window, another window's witness or an invalid handle, and fails when
    /// Windows refuses the affinity of any of them or the hook that covers what opens.
    pub fn exclude(&self, hwnd: HWND, life: &Rc<Cell<bool>>) -> Result<(), WindowError> {
        self.opening.replace(Some(Opening::cover()?));
        self.apply(hwnd, life, |_| WDA_EXCLUDEFROMCAPTURE.0)
    }

    /// Puts back the affinity read by [`Affinity::snapshot`]; a destroyed window has none. A
    /// window it came to own since gets its own.
    ///
    /// # Errors
    /// As [`Affinity::exclude`], except that a destroyed window is not an error.
    pub fn restore(&self, hwnd: HWND, life: &Rc<Cell<bool>>) -> Result<(), WindowError> {
        if self.gone() {
            return Ok(());
        }
        self.apply(hwnd, life, |window| {
            self.owned
                .iter()
                .find(|(owned, _)| *owned == window)
                .map_or(self.value, |(_, value)| *value)
        })?;
        self.opening.take();
        Ok(())
    }

    fn apply(
        &self,
        hwnd: HWND,
        life: &Rc<Cell<bool>>,
        value: impl Fn(HWND) -> u32,
    ) -> Result<(), WindowError> {
        if self.gone() || !Rc::ptr_eq(&self.destroyed, life) || hwnd.is_invalid() {
            return Err(WindowError::NotWin32);
        }
        // Each of them is asked, whatever another answered.
        let mut done = set(hwnd, value(hwnd));
        for window in owned(hwnd)? {
            let set = set(window, value(window));
            if !closed(window) {
                done = done.and(set);
            }
        }
        done
    }
}

/// A hook on the calling thread's windows, gone as it drops: one opened over an excluded window is
/// excluded as it is created, and a menu also before it moves or shows, or it never opens. It runs
/// ahead of each message: one that runs after them never hears that a menu was created.
#[derive(Debug)]
struct Opening(HHOOK);

impl Opening {
    fn cover() -> Result<Self, WindowError> {
        extern "system" fn sent(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if u32::try_from(code) == Ok(HC_ACTION) {
                let message = ptr::with_exposed_provenance::<CWPSTRUCT>(lparam.0.cast_unsigned());
                // SAFETY: for this code Windows passes the message its window is about to get.
                let CWPSTRUCT { message, hwnd, .. } = unsafe { *message };
                if message == WM_CREATE || message == WM_WINDOWPOSCHANGING && menu(hwnd) {
                    follow_owner(hwnd);
                }
            }
            // SAFETY: the arguments Windows passed to this hook.
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }
        // SAFETY: a plain read of the calling thread's id.
        let thread = unsafe { GetCurrentThreadId() };
        // SAFETY: `sent` lives for the program, and this thread alone calls it.
        let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(sent), None, thread) }?;
        Ok(Self(hook))
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        // SAFETY: the hook this value made, removed once.
        if let Err(error) = unsafe { UnhookWindowsHookEx(self.0) } {
            tracing::warn!(code = %os_code(&error), "can't stop covering opening windows");
        }
    }
}

fn follow_owner(window: HWND) {
    let covered = WDA_EXCLUDEFROMCAPTURE.0;
    // SAFETY: a read of the owner of a window being opened; none when it has none.
    let owner = unsafe { GetWindow(window, GW_OWNER) };
    // An owner that can't be read may be excluded.
    let over = owner.is_ok_and(|owner| read(owner).map_or(true, |value| value == covered));
    if (over || menu(window))
        && let Err(error) = set(window, covered)
    {
        tracing::warn!(
            ?error,
            "a window that can't be kept out of a capture won't open"
        );
        // SAFETY: a window this thread is opening.
        if let Err(error) = unsafe { DestroyWindow(window) } {
            tracing::warn!(code = %os_code(&error), "it opens uncovered: it can't be destroyed");
        }
    }
}

/// Whether `window` is a menu. Windows doesn't say which window it opened over, so each menu of
/// the thread counts as every covered window's.
fn menu(window: HWND) -> bool {
    let mut class = [0; 8];
    // SAFETY: a read of the window's class into a local.
    let length = unsafe { GetClassNameW(window, &mut class) };
    usize::try_from(length).is_ok_and(|length| class[..length].iter().eq(&MENU))
}

/// The windows of `owner`'s thread that it owns, or that one of those owns, and the thread's
/// menus, hidden ones included.
fn owned(owner: HWND) -> Result<Vec<HWND>, WindowError> {
    extern "system" fn found(window: HWND, windows: LPARAM) -> BOOL {
        let windows = ptr::with_exposed_provenance_mut::<Vec<HWND>>(windows.0.cast_unsigned());
        // SAFETY: the list `owned` keeps alive, and leaves alone, for the whole enumeration.
        unsafe { &mut *windows }.push(window);
        true.into()
    }
    let mut windows = Vec::new();
    let list = LPARAM((&raw mut windows).expose_provenance().cast_signed());
    // SAFETY: a read of the window's thread; 0, which has no windows, for one that is gone.
    let thread = unsafe { GetWindowThreadProcessId(owner, None) };
    // SAFETY: `found` only adds to `windows`, which outlives the call.
    if !unsafe { EnumThreadWindows(thread, Some(found), list) }.as_bool() {
        return Err(WindowError::NotWin32);
    }
    // SAFETY: a read of a window's owner; none when it has none or is gone.
    let owner_of = |window: &HWND| unsafe { GetWindow(*window, GW_OWNER) }.ok();
    windows.retain(|window| {
        menu(*window) || iter::successors(owner_of(window), owner_of).any(|by| by == owner)
    });
    Ok(windows)
}

fn closed(window: HWND) -> bool {
    // SAFETY: reads only whether the handle names a window.
    !unsafe { IsWindow(Some(window)) }.as_bool()
}

/// Sets `window`'s display affinity and reads it back. It is set even when it reads as `value`: a
/// hidden window reads as 0 and has its own again once shown. A refusal is no error when it reads
/// as `value`, so a window that refused its exclusion is no obstacle to the restore.
fn set(window: HWND, value: u32) -> Result<(), WindowError> {
    // SAFETY: a window of the calling UI thread, live or refused.
    let change = || unsafe { SetWindowDisplayAffinity(window, WINDOW_DISPLAY_AFFINITY(value)) };
    #[cfg(any(test, feature = "test-support"))]
    let change = || {
        if refusals::next(&refusals::SET) {
            Err(windows::Win32::Foundation::E_ACCESSDENIED.into())
        } else {
            change()
        }
    };
    let changed = change();
    if read(window)? == value {
        return Ok(());
    }
    changed?;
    Err(WindowError::AffinityNotApplied)
}

fn read(hwnd: HWND) -> Result<u32, WindowError> {
    #[cfg(any(test, feature = "test-support"))]
    if refusals::next(&refusals::READ) {
        return Err(WindowError::NotWin32);
    }
    let mut value = 0;
    // SAFETY: the current owner supplies its live window and writable DWORD.
    unsafe { GetWindowDisplayAffinity(hwnd, &raw mut value) }?;
    Ok(value)
}

#[cfg(any(test, feature = "test-support"))]
mod refusals {
    use std::cell::Cell;
    use std::thread::LocalKey;

    thread_local! {
        /// Which change of an affinity from now on Windows refuses here: 1 is the next, 0 none.
        pub(super) static SET: Cell<u32> = const { Cell::new(0) };
        /// Which read of one fails, counted the same way.
        pub(super) static READ: Cell<u32> = const { Cell::new(0) };
    }

    pub(super) fn next(count: &'static LocalKey<Cell<u32>>) -> bool {
        let left = count.get();
        count.set(left.saturating_sub(1));
        left == 1
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowDisplayAffinity, SetWindowDisplayAffinity,
        WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WINDOW_EX_STYLE, WS_DISABLED, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    use super::refusals::{READ as UNREAD, SET as REFUSED};
    use super::{Affinity, WindowError};

    /// A hidden, disabled top-level window that only this test touches.
    struct TestWindow(HWND);

    impl TestWindow {
        fn new() -> Self {
            Self::owned_by(None)
        }

        fn owned_by(owner: Option<&Self>) -> Self {
            Self::open(owner).expect("Windows creates a hidden test window")
        }

        fn open(owner: Option<&Self>) -> windows::core::Result<Self> {
            // SAFETY: creates a hidden, disabled window of the system STATIC class on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    PCWSTR::null(),
                    WS_POPUP | WS_DISABLED,
                    0,
                    0,
                    1,
                    1,
                    owner.map(|owner| owner.0),
                    None,
                    None,
                    None,
                )
            }?;
            Ok(Self(hwnd))
        }

        fn affinity(&self) -> u32 {
            let mut value = u32::MAX;
            // SAFETY: this thread created the live window; `value` is writable.
            unsafe { GetWindowDisplayAffinity(self.0, &raw mut value) }
                .expect("Windows reads the test window's affinity");
            value
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: this thread created the window and destroys it once.
            let destroyed = unsafe { DestroyWindow(self.0) };
            assert!(
                std::thread::panicking() || destroyed.is_ok(),
                "Windows destroys the test window"
            );
        }
    }

    #[test]
    fn exclusion_then_restore_puts_back_the_exact_prior_affinity() {
        let window = TestWindow::new();
        assert_eq!(window.affinity(), 0, "a new window has no affinity");
        // SAFETY: this thread created the live window.
        unsafe { SetWindowDisplayAffinity(window.0, WDA_MONITOR) }
            .expect("Windows sets the prior affinity");
        let life = Rc::new(Cell::new(false));
        let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("the affinity reads");
        assert_eq!(prior.value, WDA_MONITOR.0, "the snapshot holds the prior");
        prior
            .exclude(window.0, &life)
            .expect("the window is excluded");
        assert_eq!(window.affinity(), WDA_EXCLUDEFROMCAPTURE.0, "excluded");
        prior
            .restore(window.0, &life)
            .expect("the prior is restored");
        assert_eq!(window.affinity(), WDA_MONITOR.0, "restored to the prior");
    }

    /// Mutations: cover the window alone; stop at the windows it owns itself; fail for one that
    /// closed; miss one that opens under it, or leave it covered; go on covering after the restore.
    #[test]
    fn the_windows_it_owns_are_excluded_and_restored_with_it() {
        let window = TestWindow::new();
        let menu = TestWindow::owned_by(Some(&window));
        let submenu = TestWindow::owned_by(Some(&menu));
        let tip = TestWindow::owned_by(Some(&window));
        let apart = TestWindow::new();
        // SAFETY: this thread created the live window.
        unsafe { SetWindowDisplayAffinity(submenu.0, WDA_MONITOR) }
            .expect("Windows sets the prior affinity");
        let life = Rc::new(Cell::new(false));
        let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("the affinities read");
        drop(tip);
        let excluded = WDA_EXCLUDEFROMCAPTURE.0;
        prior.exclude(window.0, &life).expect("all are excluded");
        let all = [&window, &menu, &submenu, &apart].map(TestWindow::affinity);
        assert_eq!(all, [excluded, excluded, excluded, 0]);
        let late = TestWindow::owned_by(Some(&window));
        let nested = TestWindow::owned_by(Some(&late));
        let beside = TestWindow::owned_by(Some(&apart));
        let all = [&late, &nested, &beside].map(TestWindow::affinity);
        assert_eq!(all, [excluded, excluded, 0], "opened under the exclusion");
        prior.restore(window.0, &life).expect("all are restored");
        let after = TestWindow::owned_by(Some(&window));
        let all = [&window, &menu, &submenu, &late, &nested, &after].map(TestWindow::affinity);
        assert_eq!(all, [0, 0, WDA_MONITOR.0, 0, 0, 0]);
    }

    /// Mutations: stop at the window that refused; let it fail the restore; keep the hook after a
    /// restore or after the receipt is dropped.
    #[test]
    fn an_exclusion_refused_halfway_is_undone_by_its_restore_or_its_drop() {
        let excluded = WDA_EXCLUDEFROMCAPTURE.0;
        for restored in [true, false] {
            let window = TestWindow::new();
            let owned = [(); 2].map(|()| TestWindow::owned_by(Some(&window)));
            let life = Rc::new(Cell::new(false));
            let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("they read");
            REFUSED.set(2);
            assert!(prior.exclude(window.0, &life).is_err(), "one refused");
            assert_eq!(window.affinity(), excluded, "the window itself is covered");
            let under = TestWindow::owned_by(Some(&window));
            assert_eq!(under.affinity(), excluded, "and what opens over it");
            drop(under);
            if restored {
                // The same one refuses again.
                REFUSED.set(2);
                prior.restore(window.0, &life).expect("all are restored");
                assert_eq!(REFUSED.get(), 0, "it was asked");
                let all = [&window, &owned[0], &owned[1]].map(TestWindow::affinity);
                assert_eq!(all, [0; 3]);
                // SAFETY: this thread created the live window.
                unsafe { SetWindowDisplayAffinity(window.0, WDA_EXCLUDEFROMCAPTURE) }
                    .expect("a hook left behind would follow this");
            }
            drop(prior);
            let after = TestWindow::owned_by(Some(&window));
            assert_eq!(after.affinity(), 0, "the hook is gone");
        }
    }

    /// Mutations: let it open uncovered; take an owner that can't be read for one not excluded.
    #[test]
    fn a_window_that_cannot_be_covered_does_not_open_under_an_exclusion() {
        let window = TestWindow::new();
        let life = Rc::new(Cell::new(false));
        let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("the affinity reads");
        prior.exclude(window.0, &life).expect("it is excluded");
        for (unread, refused, opens) in [(0, 1, false), (1, 1, false), (1, 0, true), (0, 0, true)] {
            UNREAD.set(unread);
            REFUSED.set(refused);
            let next = TestWindow::open(Some(&window)).ok();
            assert_eq!(
                next.map(|next| next.affinity()),
                opens.then_some(WDA_EXCLUDEFROMCAPTURE.0),
                "read of its owner failed: {unread}, its cover refused: {refused}"
            );
        }
        prior.restore(window.0, &life).expect("all are restored");
    }

    #[test]
    fn another_windows_witness_is_refused_and_changes_nothing() {
        let window = TestWindow::new();
        let life = Rc::new(Cell::new(false));
        let other = Rc::new(Cell::new(false));
        let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("the affinity reads");
        assert!(
            matches!(prior.exclude(window.0, &other), Err(WindowError::NotWin32)),
            "exclude refuses another witness"
        );
        assert_eq!(window.affinity(), 0, "the refused exclude changed nothing");
        prior
            .exclude(window.0, &life)
            .expect("the window is excluded");
        assert!(
            matches!(prior.restore(window.0, &other), Err(WindowError::NotWin32)),
            "restore refuses another witness"
        );
        assert_eq!(
            window.affinity(),
            WDA_EXCLUDEFROMCAPTURE.0,
            "the refused restore changed nothing"
        );
    }

    #[test]
    fn a_destroyed_witness_refuses_and_restore_is_a_quiet_no_op() {
        let window = TestWindow::new();
        let life = Rc::new(Cell::new(false));
        let prior = Affinity::snapshot(window.0, Rc::clone(&life)).expect("the affinity reads");
        prior
            .exclude(window.0, &life)
            .expect("the window is excluded");
        life.set(true);
        assert!(prior.gone(), "the snapshot sees the destruction");
        assert!(
            matches!(
                Affinity::snapshot(window.0, Rc::clone(&life)),
                Err(WindowError::NotWin32)
            ),
            "snapshot refuses a destroyed window"
        );
        assert!(
            matches!(prior.exclude(window.0, &life), Err(WindowError::NotWin32)),
            "exclude refuses a destroyed window"
        );
        assert!(
            matches!(prior.restore(window.0, &life), Ok(())),
            "restore of a destroyed window is not an error"
        );
        assert_eq!(
            window.affinity(),
            WDA_EXCLUDEFROMCAPTURE.0,
            "nothing was applied after the destruction"
        );
    }
}
