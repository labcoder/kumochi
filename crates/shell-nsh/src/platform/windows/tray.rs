//! The dock's tray icon on the UI thread: core's icon and menu on the dock's proxy, and what the
//! menu shows. A pick, a failed menu and a lost icon go to the pump, which decides; nothing here
//! logs. Only this state is read in the proxy's callback, never the dock, so a tray message that
//! the framework's `WM_SIZE` wait lets through inside a dock turn still reaches the pump.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use async_channel::Sender;
use kumochi_shell_core::escape::Escape;
use kumochi_shell_core::platform::presence::{TrayIcon, TrayMenu, TrayMessage, WindowError};
use nsh_core::element::Owner;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, HICON, IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadImageW, SM_CXSMICON, SetTimer,
    WM_NCDESTROY, WM_SETTINGCHANGE, WM_TIMER,
};
use windows::core::PCWSTR;

use super::binding;
use crate::platform::shell::tray::{Reply, Ticket};
use crate::platform::shell::{NativeEvent, Pick};
use crate::platform::tray_menu::{Labels, picked};

const MENU_TIMER: usize = usize::MAX;
/// The executable's tray icons, as `build.rs` packs them: the white outline for a dark taskbar
/// and the dark one for a light taskbar.
const ON_DARK: u16 = 2;
const ON_LIGHT: u16 = 3;

/// A queued menu: its ticket, its point and the peek's Esc control to mirror.
type Queued = (Ticket, [i32; 2], Option<(Escape, u64)>);

pub(super) fn ask_menu(
    ticket: Ticket,
    at: [i32; 2],
    escape: Option<(Escape, u64)>,
    root: Owner,
    natives: &Sender<NativeEvent>,
) {
    let natives = natives.clone();
    super::ask(
        move || super::dock::tray_menu(ticket, at, escape),
        None,
        root,
        move |armed| {
            if armed.flatten() != Some(true) {
                drop(natives.try_send(NativeEvent::Tray(Reply::MenuClosed(ticket, None))));
            }
        },
    );
}

thread_local! {
    static TIP: RefCell<(String, Weak<TrayIcon>)> = const { RefCell::new((String::new(), Weak::new())) };
}

pub(super) fn tooltip(text: &str) {
    let tray = TIP.with_borrow_mut(|(tip, installed)| {
        text.clone_into(tip);
        installed.upgrade()
    });
    if tray.is_some_and(|tray| tray.set_tooltip(text).is_err()) {
        binding::tell(NativeEvent::Noted("the tray refused its status text"));
    }
}

pub(super) fn give_back() {
    if let Some(tray) = TIP.with_borrow(|(_, tray)| tray.upgrade()) {
        tray.give_back();
    }
}

pub(super) fn secondary_held() -> bool {
    TIP.with_borrow(|(_, tray)| tray.upgrade())
        .is_some_and(|tray| tray.secondary_held())
}

/// One dock's tray, shared by the dock and its proxy's callback.
pub(super) struct TrayState {
    tray: OnceCell<Rc<TrayIcon>>,
    labels: Labels,
    /// The placed position's index; `usize::MAX`, which checks nothing, before the first.
    pub(super) position: Cell<usize>,
    retry: Cell<Option<u64>>,
    pending: Cell<Option<Queued>>,
    /// The icon was refused, or Explorer's re-add was.
    lost: Cell<bool>,
    /// The icon the tray shows, kept alive while it does.
    icon: RefCell<Option<Icon>>,
}

impl TrayState {
    /// The tray's labels, and no icon until `install`.
    pub(super) fn new() -> Self {
        Self {
            tray: OnceCell::new(),
            labels: Labels::english(),
            position: Cell::new(usize::MAX),
            retry: Cell::default(),
            pending: Cell::default(),
            lost: Cell::new(false),
            icon: RefCell::new(None),
        }
    }

    /// Adds the icon to `proxy`; a refusal leaves the dock working without a tray.
    pub(super) fn install(&self, proxy: HWND) {
        let text = TIP.with_borrow(|(tip, _)| tip.clone());
        let shown = Icon::load(for_taskbar());
        match add(proxy, shown.as_ref().map(|icon| icon.handle), &text) {
            Ok(tray) => {
                tray.hand_over_window_picks();
                let icon = Rc::new(tray);
                TIP.with_borrow_mut(|(_, installed)| *installed = Rc::downgrade(&icon));
                drop(self.tray.set(icon));
            }
            Err(_) => self.lose("the tray refused the icon"),
        }
        self.icon.replace(shown);
    }

    /// Shows the icon `id` unless it shows already. The tray keeps the new icon even when
    /// Explorer refuses the swap, so its next re-add shows a live icon in the right scheme.
    fn show(&self, id: u16) {
        let Some(tray) = self.tray.get() else {
            return;
        };
        if self
            .icon
            .borrow()
            .as_ref()
            .is_some_and(|icon| icon.id == id)
        {
            return;
        }
        let Some(icon) = Icon::load(id) else {
            return;
        };
        let swapped = tray.set_icon(icon.handle);
        self.icon.replace(Some(icon));
        if swapped.is_err() {
            binding::tell(NativeEvent::Noted("the tray refused its icon"));
        }
    }

    /// Enables Retry for the offer `id`, or omits it for `None`, and says whether a menu can
    /// offer it: the icon is added and not lost.
    pub(super) fn offer(&self, id: Option<u64>) -> bool {
        self.retry.set(id);
        self.tray.get().is_some() && !self.lost.get()
    }

    /// Removes the icon, while the proxy's window still lives.
    pub(super) fn forget(&self, proxy: Option<HWND>) {
        if let Some((ticket, ..)) = self.pending.take() {
            if let Some(proxy) = proxy {
                stop_timer(proxy);
            }
            binding::tell(NativeEvent::Tray(Reply::MenuClosed(ticket, None)));
        }
        if let Some(tray) = self.tray.get() {
            tray.forget();
        }
    }

    pub(super) fn queue_menu(
        &self,
        proxy: HWND,
        ticket: Ticket,
        at: [i32; 2],
        escape: Option<(Escape, u64)>,
    ) -> bool {
        if self.tray.get().is_none() || self.lost.get() || self.pending.get().is_some() {
            return false;
        }
        // SAFETY: this is the dock's live proxy, and the tray owns this timer's ID.
        if unsafe { SetTimer(Some(proxy), MENU_TIMER, 10, None) } == 0 {
            return false;
        }
        self.pending.set(Some((ticket, at, escape)));
        true
    }

    /// Answers a primary activation or menu request; everything else gets default processing.
    pub(super) fn on_message(
        &self,
        proxy: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        destroyed: &Cell<bool>,
    ) -> Option<LRESULT> {
        if message == WM_TIMER && wparam.0 == MENU_TIMER {
            if !super::dock::busy()
                && let Some((ticket, at, escape)) = self.pending.take()
            {
                stop_timer(proxy);
                let pick = self.show_menu(at, escape, destroyed);
                binding::tell(NativeEvent::Tray(Reply::MenuClosed(ticket, pick)));
            }
            return Some(LRESULT(0));
        }
        if message == WM_NCDESTROY {
            self.forget(None);
        }
        if message == WM_SETTINGCHANGE {
            self.show(for_taskbar());
        }
        let tray = self.tray.get()?;
        match tray.on_message(message, wparam, lparam) {
            TrayMessage::NotTray | TrayMessage::Seen | TrayMessage::ReAdded(Ok(())) => None,
            TrayMessage::ReAdded(Err(_)) => {
                self.lose("the tray icon couldn't be added back");
                None
            }
            TrayMessage::Select(_) => {
                binding::tell(NativeEvent::TrayClicked);
                Some(LRESULT(0))
            }
            TrayMessage::SecondaryPress => {
                super::typing::tray_pressed();
                None
            }
            TrayMessage::Menu(point) => {
                binding::tell(NativeEvent::TrayMenu(point));
                Some(LRESULT(0))
            }
        }
    }

    fn show_menu(
        &self,
        at: [i32; 2],
        escape: Option<(Escape, u64)>,
        destroyed: &Cell<bool>,
    ) -> Option<Pick> {
        let tray = self.tray.get()?;
        let offer = self.retry.get();
        if let Ok(pick) = super::typing::tray_menu(tray, &self.menu(escape), at, destroyed) {
            pick.and_then(|pick| picked(pick, offer, escape))
        } else {
            binding::tell(NativeEvent::Noted("the tray menu failed"));
            None
        }
    }

    fn menu(&self, escape: Option<(Escape, u64)>) -> TrayMenu<'_> {
        self.labels
            .menu(self.position.get(), self.retry.get(), escape)
    }

    fn lose(&self, note: &'static str) {
        self.lost.set(true);
        binding::tell(NativeEvent::TrayLost(note));
    }
}

fn stop_timer(proxy: HWND) {
    // SAFETY: the live proxy and the timer both belong to this UI thread.
    let _stopped = unsafe { KillTimer(Some(proxy), MENU_TIMER) };
}

/// The tray icon that reads on the taskbar's color scheme.
fn for_taskbar() -> u16 {
    if super::scheme::taskbar_dark() {
        ON_DARK
    } else {
        ON_LIGHT
    }
}

/// One of the executable's icons at the notification area's size, destroyed when dropped.
struct Icon {
    id: u16,
    handle: HICON,
}

impl Icon {
    /// The icon resource `id` at the system's small-icon size, or `None` if the executable
    /// lacks it.
    // shortcut: the size follows the DPI the process started at, so a primary-scale change
    // shows a scaled icon until restart; load with LoadIconMetric(LIM_SMALL) if that looks soft.
    fn load(id: u16) -> Option<Self> {
        // SAFETY: a plain query.
        let dpi = unsafe { GetDpiForSystem() };
        // SAFETY: a plain query.
        let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
        // SAFETY: a plain call naming this executable's module, which lives for the program.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
        let name = PCWSTR(std::ptr::without_provenance(usize::from(id)));
        // SAFETY: the module is live and the name is an integer resource ID, as `LoadImageW`
        // takes one; the icon it makes is this owner's.
        let handle = unsafe {
            LoadImageW(
                Some(HINSTANCE::from(module)),
                name,
                IMAGE_ICON,
                side,
                side,
                LR_DEFAULTCOLOR,
            )
        };
        Some(Self {
            id,
            handle: HICON(handle.ok()?.0),
        })
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: `LoadImageW` made this icon without `LR_SHARED`, and only this owner destroys it.
        let _destroyed = unsafe { DestroyIcon(self.handle) };
    }
}

#[cfg(not(test))]
fn add(proxy: HWND, icon: Option<HICON>, tooltip: &str) -> Result<TrayIcon, WindowError> {
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    let icon = match icon {
        Some(icon) => icon,
        // SAFETY: loads a shared system icon, which is never destroyed.
        None => unsafe { LoadIconW(None, IDI_APPLICATION) }?,
    };
    TrayIcon::add(proxy, icon, tooltip)
}

/// The tests' icon, which only their notification area sees.
#[cfg(test)]
fn add(proxy: HWND, _: Option<HICON>, _: &str) -> Result<TrayIcon, WindowError> {
    TrayIcon::add_for_test(proxy, tests::NOTIFY.get())
}

#[cfg(test)]
pub(super) mod tests {
    use windows::Win32::UI::Shell::{NOTIFY_ICON_MESSAGE, NOTIFYICONDATAW};

    use super::*;

    /// What a notification area answers.
    pub(in crate::platform::windows) type Notify =
        fn(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool;

    fn takes_everything(_: NOTIFY_ICON_MESSAGE, _: &NOTIFYICONDATAW) -> bool {
        true
    }

    thread_local! {
        /// The tests' notification area, in place of the shell's.
        pub(in crate::platform::windows) static NOTIFY: Cell<Notify> = const { Cell::new(takes_everything) };
    }

    #[test]
    fn a_new_trays_menu_checks_nothing_and_an_offer_enables_retry() {
        let state = TrayState::new();
        let menu = state.menu(None);
        let open = format!("Open {}", kumochi_protocol::constants::DISPLAY_NAME);
        assert_eq!(menu.open, Some(open.as_str()));
        assert_eq!(menu.settings, Some("Settings"));
        assert_eq!(menu.open_window, Some("Open as window"));
        assert_eq!(menu.retry, None);
        assert_eq!((menu.position, menu.retry_enabled), (usize::MAX, false));
        assert!(!state.offer(Some(1)), "no icon, so nothing to offer it in");
        assert!(state.menu(None).retry_enabled);
        assert_eq!(state.menu(None).retry, Some("Retry"));
        assert!(!state.offer(None));
        assert!(!state.menu(None).retry_enabled, "withdrawn");
    }

    #[test]
    fn the_executable_carries_the_app_icon_and_both_tray_icons() {
        for id in [1, ON_DARK, ON_LIGHT] {
            assert!(Icon::load(id).is_some(), "icon resource {id}");
        }
        assert!(Icon::load(4).is_none(), "nothing past the three");
    }

    #[test]
    fn the_tray_swaps_its_icon_only_when_the_taskbar_needs_the_other_one() {
        use windows::Win32::UI::Shell::{NIF_ICON, NIM_MODIFY};

        use super::super::binding::tests::Window;

        fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
            if message == NIM_MODIFY && data.uFlags.contains(NIF_ICON) {
                SWAPS.with_borrow_mut(|swaps| swaps.push(data.hIcon.0.addr()));
            }
            true
        }
        thread_local! { static SWAPS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }
        NOTIFY.set(notify);
        let proxy = Window::top_level();
        let state = TrayState::new();
        state.install(proxy.0);
        state.show(ON_DARK);
        let shown = |state: &TrayState| {
            state
                .icon
                .borrow()
                .as_ref()
                .map(|icon| (icon.id, icon.handle.0.addr()))
        };
        let (id, dark) = shown(&state).expect("an icon");
        assert_eq!(id, ON_DARK);
        SWAPS.take();
        state.show(ON_DARK);
        assert!(SWAPS.take().is_empty(), "the icon it shows already");
        state.show(ON_LIGHT);
        let (id, light) = shown(&state).expect("an icon");
        assert_eq!((id, SWAPS.take()), (ON_LIGHT, vec![light]));
        assert_ne!(light, dark, "a new icon for the other scheme");
        let wanted = for_taskbar();
        state.show(if wanted == ON_DARK { ON_LIGHT } else { ON_DARK });
        let changed = state.on_message(
            proxy.0,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(0),
            &Cell::new(false),
        );
        assert_eq!(changed, None, "default processing follows");
        assert_eq!(
            shown(&state).map(|(id, _)| id),
            Some(wanted),
            "a settings change re-reads the taskbar"
        );
        state.forget(Some(proxy.0));
        NOTIFY.set(takes_everything);
    }

    #[test]
    fn a_refused_swap_keeps_the_new_icon_alive_for_explorers_re_add() {
        use windows::Win32::UI::Shell::{NIM_ADD, NIM_MODIFY};
        use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
        use windows::core::w;

        use super::super::binding::tests::Window;

        fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
            if message == NIM_ADD {
                ADDED.with_borrow_mut(|added| added.push(data.hIcon.0.addr()));
            }
            message != NIM_MODIFY
        }
        thread_local! { static ADDED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }
        NOTIFY.set(notify);
        let proxy = Window::top_level();
        let (natives, heard) = async_channel::unbounded();
        binding::watch(natives);
        let state = TrayState::new();
        state.install(proxy.0);
        let other = if for_taskbar() == ON_DARK {
            ON_LIGHT
        } else {
            ON_DARK
        };
        state.show(other);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Noted("the tray refused its icon"))
        ));
        let kept = state
            .icon
            .borrow()
            .as_ref()
            .map(|icon| (icon.id, icon.handle.0.addr()));
        let (id, handle) = kept.expect("the refused icon is kept");
        assert_eq!(id, other);
        ADDED.take();
        // SAFETY: a plain call with a NUL-terminated literal.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        state.on_message(
            proxy.0,
            taskbar_created,
            WPARAM(0),
            LPARAM(0),
            &Cell::new(false),
        );
        assert_eq!(
            ADDED.take(),
            vec![handle],
            "the re-add shows the live, kept icon"
        );
        state.forget(Some(proxy.0));
        NOTIFY.set(takes_everything);
    }

    #[test]
    fn a_proxy_retires_each_queued_menu_only_once() {
        use super::super::binding::tests::Window;

        let proxy = Window::top_level();
        let state = TrayState::new();
        let (natives, heard) = async_channel::unbounded();
        binding::watch(natives);
        let first = Ticket::new(3);
        assert!(
            !state.queue_menu(proxy.0, first, [10, 20], None),
            "no installed icon"
        );
        state.install(proxy.0);
        assert!(state.queue_menu(proxy.0, first, [10, 20], None));
        assert!(!state.queue_menu(proxy.0, Ticket::new(4), [30, 40], None));
        state.forget(Some(proxy.0));
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Tray(Reply::MenuClosed(ticket, None))) if ticket == first
        ));
        let tick = |state: &TrayState| {
            assert_eq!(
                state.on_message(
                    proxy.0,
                    WM_TIMER,
                    WPARAM(MENU_TIMER),
                    LPARAM(0),
                    &Cell::new(false),
                ),
                Some(LRESULT(0))
            );
        };
        tick(&state);
        assert!(heard.is_empty(), "the queued tick cannot retire it again");

        let other = TrayState::new();
        other.install(proxy.0);
        let second = Ticket::new(4);
        assert!(other.queue_menu(proxy.0, second, [30, 40], None));
        other.tray.get().expect("installed").forget();
        tick(&other);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Tray(Reply::MenuClosed(ticket, None))) if ticket == second
        ));
        tick(&other);
        assert!(
            heard.is_empty(),
            "dispatch and withdrawal cannot both retire a ticket"
        );
    }
}
