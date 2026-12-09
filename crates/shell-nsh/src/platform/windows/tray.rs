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
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, WM_NCDESTROY, WM_TIMER};

use super::binding;
use crate::platform::shell::tray::{Reply, Ticket};
use crate::platform::shell::{NativeEvent, Pick};
use crate::platform::tray_menu::{Labels, picked};

const MENU_TIMER: usize = usize::MAX;

/// A queued menu: its ticket, its point and the peek's Esc control to mirror.
type Queued = (Ticket, [i32; 2], Option<Escape>);

pub(super) fn ask_menu(
    ticket: Ticket,
    at: [i32; 2],
    escape: Option<Escape>,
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
        }
    }

    /// Adds the icon to `proxy`; a refusal leaves the dock working without a tray.
    pub(super) fn install(&self, proxy: HWND) {
        let text = TIP.with_borrow(|(tip, _)| tip.clone());
        match add(proxy, &text) {
            Ok(tray) => {
                let icon = Rc::new(tray);
                TIP.with_borrow_mut(|(_, installed)| *installed = Rc::downgrade(&icon));
                drop(self.tray.set(icon));
            }
            Err(_) => self.lose("the tray refused the icon"),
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
        escape: Option<Escape>,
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
        escape: Option<Escape>,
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

    fn menu(&self, escape: Option<Escape>) -> TrayMenu<'_> {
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

#[cfg(not(test))]
fn add(proxy: HWND, tooltip: &str) -> Result<TrayIcon, WindowError> {
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    // SAFETY: loads a shared system icon, which is never destroyed.
    let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }?;
    TrayIcon::add(proxy, icon, tooltip)
}

/// The tests' icon, which only their notification area sees.
#[cfg(test)]
fn add(proxy: HWND, _: &str) -> Result<TrayIcon, WindowError> {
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
