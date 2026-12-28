use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    NIM_ADD, NIM_DELETE, NIM_SETVERSION, NIN_BALLOONSHOW, NIN_SELECT, NINF_KEY,
    NOTIFY_ICON_MESSAGE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongPtrW, HICON, IsWindow, MF_GRAYED, MF_STRING, SendMessageW, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CONTEXTMENU, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_TIMER,
    WS_VISIBLE,
};

use super::{
    Route, TRAY_ID, TRAY_MESSAGE, TrayIcon, TrayMenu, TrayMessage, TrayPick, checked, picked,
    retry_flags, route,
};
use crate::platform::presence::WindowError;

thread_local! {
    /// Every request `fake` got on this test's thread: the request, the window and the icon.
    static CALLS: RefCell<Vec<(NOTIFY_ICON_MESSAGE, HWND, u32)>> = const { RefCell::new(Vec::new()) };
    /// The one request `fake` refuses.
    static REFUSE: Cell<Option<NOTIFY_ICON_MESSAGE>> = const { Cell::new(None) };
}

/// Stands in for the notification area, so no test shows a real icon.
fn fake(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    CALLS.with_borrow_mut(|calls| calls.push((message, data.hWnd, data.uID)));
    REFUSE.get() != Some(message)
}

fn owner() -> HWND {
    HWND(std::ptr::without_provenance_mut(0x1234))
}

/// The requests since the last call, each checked to name the owner's own icon.
fn taken() -> Vec<NOTIFY_ICON_MESSAGE> {
    CALLS
        .take()
        .into_iter()
        .map(|(message, hwnd, id)| {
            assert_eq!((hwnd, id), (owner(), TRAY_ID), "only the owner's own icon");
            message
        })
        .collect()
}

fn add(refuse: Option<NOTIFY_ICON_MESSAGE>) -> Result<TrayIcon, WindowError> {
    REFUSE.set(refuse);
    TrayIcon::add_with(owner(), HICON::default(), "Kumochi", fake)
}

/// Labels no test reads.
static NO_LABELS: [String; 9] = [const { String::new() }; 9];

/// A menu with Retry enabled.
fn enabled() -> TrayMenu<'static> {
    TrayMenu {
        open: None,
        open_window: None,
        settings: None,
        position_menu: "",
        positions: &NO_LABELS,
        escape: None,
        retry: Some(""),
        update: None,
        quit: "",
        position: 0,
        retry_enabled: true,
    }
}

fn disabled() -> TrayMenu<'static> {
    TrayMenu {
        retry_enabled: false,
        ..enabled()
    }
}

fn send(tray: &TrayIcon, message: u32) -> TrayMessage {
    tray.on_message(message, WPARAM(0), LPARAM(0))
}

/// The version 4 callback's `lParam`: the icon in the high word, the event in the low one.
fn callback(event: u32) -> LPARAM {
    LPARAM(isize::try_from((TRAY_ID << 16) | event).expect("fits a parameter"))
}

#[test]
fn a_cancelled_menu_picks_nothing() {
    assert_eq!(
        picked(&enabled(), 0),
        None,
        "a dismissed menu, Retry enabled"
    );
    assert_eq!(
        picked(&disabled(), 0),
        None,
        "a dismissed menu, Retry disabled"
    );
}

#[test]
fn tray_menu_dismissal_keeps_the_panel_and_never_overrides_another_foreground() {
    let panel = owner();
    let other = HWND(std::ptr::without_provenance_mut(3));
    assert!(
        !super::MenuTarget::Panel(panel).borrowed(panel),
        "Escape leaves the panel, not the taskbar, with the keyboard"
    );
    assert!(
        !super::MenuTarget::Panel(panel).borrowed(other),
        "a click-away stays in the other app"
    );
    assert!(
        super::MenuTarget::Popup(panel).borrowed(panel),
        "the standalone menu hands foreground back while it still owns it"
    );
    assert!(!super::MenuTarget::Popup(panel).borrowed(other));
}

#[test]
fn the_tray_receiver_is_not_the_menu_owner_and_unconfirmed_foreground_refuses() {
    let tray = add(None).expect("an icon");
    taken();
    let from = owner();
    let destroyed = Cell::new(false);
    tray.with_popup(&destroyed, |target, _, live| {
        let hwnd = target.hwnd();
        assert_ne!(hwnd, tray.data.hWnd, "the hit proxy does not host menus");
        for refused in [false, true] {
            assert!(
                !super::menu_foreground(hwnd, from, live, || true, || from, |received| {
                    assert_eq!(received, hwnd);
                    !refused
                }),
                "neither an explicit refusal nor a successful call without the foreground admits tracking"
            );
        }
        let front = Cell::new(from);
        assert!(super::menu_foreground(hwnd, from, live, || true, || front.get(), |received| {
            front.set(received);
            true
        }));
        Ok(super::MenuExit::Refused)
    }).unwrap();
}

fn exists(hwnd: HWND) -> bool {
    // SAFETY: a plain query; a handle that names no window answers false.
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

/// Whether the window's own style says shown, which a test desktop's visibility can't hide.
fn styled_visible(hwnd: HWND) -> bool {
    // SAFETY: a plain query of this thread's live window.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
    isize::try_from(WS_VISIBLE.0).is_ok_and(|visible| style & visible != 0)
}

/// Runs one standalone menu that answers `pick`, and returns the pick and its owner window.
fn menu_picking(tray: &TrayIcon, pick: Option<TrayPick>) -> (Option<TrayPick>, HWND) {
    let owner = Cell::new(HWND::default());
    let answer = tray
        .with_popup(&Cell::new(false), |target, _, _| {
            owner.set(target.hwnd());
            Ok(super::MenuExit::Tracked(pick))
        })
        .expect("a menu");
    (answer, owner.get())
}

/// A pick that may open a Kumochi window leaves the menu's owner, and with it the foreground the
/// tray's click gave the menu, to that window; any other pick or a dismissal ends the owner with
/// the menu. Mutation: give every pick's foreground back, as before OSC-1761, and no owner is kept.
#[test]
fn a_pick_that_opens_a_window_keeps_the_menu_owner_until_its_handover_ends() {
    let tray = add(None).expect("an icon");
    tray.hand_over_window_picks();
    for (pick, kept) in [
        (Some(TrayPick::Settings), true),
        (Some(TrayPick::OpenWindow), true),
        (Some(TrayPick::Quit), true),
        (Some(TrayPick::Update), true),
        (Some(TrayPick::Open), false),
        (Some(TrayPick::Position(0)), false),
        (Some(TrayPick::Retry), false),
        (Some(TrayPick::Escape), false),
        (None, false),
    ] {
        let (answer, owner) = menu_picking(&tray, pick);
        assert_eq!((answer, exists(owner)), (pick, kept), "{pick:?}");
        if kept {
            // SAFETY: the kept owner is this thread's live window; this is its own timer's tick.
            unsafe {
                SendMessageW(
                    owner,
                    WM_TIMER,
                    Some(WPARAM(super::tray_window::HANDOVER_TIMER)),
                    None,
                )
            };
            assert!(!exists(owner), "{pick:?}: the handover's end destroys it");
        }
    }
}

/// A kept owner never competes for the foreground: it hides once another window activates, and
/// the owner's give-back or the next menu destroys it before that menu samples the front.
/// Mutations: no hide on deactivation; no give-back; the next menu leaves the old owner alive.
#[test]
fn a_kept_owner_hides_on_deactivation_and_ends_at_give_back_or_the_next_menu() {
    let tray = add(None).expect("an icon");
    tray.hand_over_window_picks();
    let (_, owner) = menu_picking(&tray, Some(TrayPick::Settings));
    assert!(styled_visible(owner), "kept, shown and still in front");
    // SAFETY: this thread's live window, told it lost activation, as a window taking it does.
    unsafe {
        SendMessageW(
            owner,
            WM_ACTIVATE,
            Some(WPARAM(usize::try_from(WA_INACTIVE).expect("fits"))),
            None,
        )
    };
    assert_eq!(
        (exists(owner), styled_visible(owner)),
        (true, false),
        "hidden, so Windows can't activate it again"
    );
    tray.give_back();
    assert!(!exists(owner), "the owner's give-back ends it");
    tray.give_back();

    let (_, first) = menu_picking(&tray, Some(TrayPick::OpenWindow));
    let alive_at_next_menu = Cell::new(true);
    tray.with_popup(&Cell::new(false), |_, _, _| {
        alive_at_next_menu.set(exists(first));
        Ok(super::MenuExit::Tracked(None))
    })
    .expect("a menu");
    assert!(!alive_at_next_menu.get(), "the next menu ends it first");
}

/// Without the opt-in, as for GPUI's tray, every pick ends the menu's owner with the menu, as
/// before OSC-1761, and the owner never hides itself on deactivation. Mutations: hand over by
/// default; hide every owner on deactivation.
#[test]
fn an_icon_that_never_opted_in_ends_every_owner_with_its_menu() {
    let tray = add(None).expect("an icon");
    for pick in [
        Some(TrayPick::Settings),
        Some(TrayPick::OpenWindow),
        Some(TrayPick::Quit),
        Some(TrayPick::Position(0)),
        None,
    ] {
        let shown_after_deactivation = Cell::new(false);
        let owner = Cell::new(HWND::default());
        let answer = tray
            .with_popup(&Cell::new(false), |target, _, _| {
                let hwnd = target.hwnd();
                owner.set(hwnd);
                // SAFETY: this thread's live window, told it lost activation.
                unsafe {
                    SendMessageW(
                        hwnd,
                        WM_ACTIVATE,
                        Some(WPARAM(usize::try_from(WA_INACTIVE).expect("fits"))),
                        None,
                    )
                };
                shown_after_deactivation.set(styled_visible(hwnd));
                Ok(super::MenuExit::Tracked(pick))
            })
            .expect("a menu");
        assert_eq!(
            (answer, shown_after_deactivation.get(), exists(owner.get())),
            (pick, true, false),
            "{pick:?}"
        );
    }
}

#[test]
fn each_of_the_nine_positions_maps_exactly() {
    let commands = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    for (position, command) in commands.into_iter().enumerate() {
        assert_eq!(
            picked(&enabled(), command),
            Some(TrayPick::Position(position)),
            "command {command}"
        );
        assert_eq!(
            picked(&disabled(), command),
            Some(TrayPick::Position(position)),
            "command {command} without Retry"
        );
        assert_eq!(
            checked(position),
            u32::try_from(command).ok(),
            "position {position}"
        );
    }
    assert_eq!(checked(9), None, "one past the ninth position");
    assert_eq!(checked(usize::MAX), None, "far past it");
    for command in [0, 10, 11, 12] {
        assert!(
            !matches!(picked(&enabled(), command), Some(TrayPick::Position(_))),
            "command {command} is no position"
        );
    }
    assert_eq!(picked(&enabled(), 12), None, "Open wasn't offered");
}

#[test]
fn a_disabled_retry_cannot_execute() {
    assert_eq!(picked(&disabled(), 10), None, "a disabled Retry");
    assert_eq!(
        picked(&enabled(), 10),
        Some(TrayPick::Retry),
        "an enabled Retry"
    );
    assert_eq!(
        picked(&disabled(), 11),
        Some(TrayPick::Quit),
        "Quit is always there"
    );
    assert_eq!(
        retry_flags(&disabled()),
        MF_STRING | MF_GRAYED,
        "greyed when disabled"
    );
    assert_eq!(retry_flags(&enabled()), MF_STRING, "plain when enabled");
}

#[test]
fn the_secondary_tray_gesture_is_identified_before_the_context_menu_arrives() {
    use windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONDOWN;
    let created = WM_APP + 0x200;
    let own_press = route(TRAY_MESSAGE, callback(WM_RBUTTONDOWN), created);
    assert_eq!(
        own_press,
        Route::SecondaryPress,
        "a held right press precedes the menu request"
    );
    let other = LPARAM(isize::try_from(((TRAY_ID + 1) << 16) | WM_RBUTTONDOWN).expect("fits"));
    assert_eq!(
        route(TRAY_MESSAGE, other, created),
        Route::Seen,
        "not this icon"
    );
    assert_eq!(
        route(TRAY_MESSAGE, callback(WM_MOUSEMOVE), created),
        Route::Seen,
        "hover is not intent"
    );
    assert_eq!(
        route(TRAY_MESSAGE, callback(WM_CONTEXTMENU), created),
        Route::Menu
    );
}

#[test]
fn open_is_a_pick_only_when_the_menu_offers_it() {
    let menu = TrayMenu {
        open: Some("Open"),
        ..disabled()
    };
    assert_eq!(picked(&menu, 12), Some(TrayPick::Open));
    assert_eq!(picked(&menu, 13), None, "past the last command");
}

#[test]
fn window_open_and_retry_need_their_visible_menu_items() {
    let menu = TrayMenu {
        open_window: Some("Open as window"),
        retry: None,
        ..enabled()
    };
    assert_eq!(picked(&menu, 14), Some(TrayPick::OpenWindow));
    assert_eq!(picked(&enabled(), 14), None);
    assert_eq!(picked(&menu, 10), None);
    assert_eq!(picked(&enabled(), 10), Some(TrayPick::Retry));
}

#[test]
fn escape_is_a_pick_only_while_the_menu_shows_it() {
    let menu = TrayMenu {
        escape: Some("Stop"),
        ..enabled()
    };
    assert_eq!(picked(&menu, 15), Some(TrayPick::Escape));
    assert_eq!(picked(&enabled(), 15), None);
}

#[test]
fn restart_to_update_is_a_pick_only_while_the_menu_shows_it() {
    let menu = TrayMenu {
        update: Some("Restart to update"),
        ..enabled()
    };
    assert_eq!(picked(&menu, 16), Some(TrayPick::Update));
    assert_eq!(picked(&enabled(), 16), None);
}

#[test]
fn a_partial_add_unwinds() {
    let result = add(Some(NIM_SETVERSION));
    assert!(
        matches!(result, Err(WindowError::Tray)),
        "the tray's refusal"
    );
    assert_eq!(
        taken(),
        [NIM_ADD, NIM_SETVERSION, NIM_DELETE],
        "the icon is removed once, and the drop sends nothing more"
    );
}

#[test]
fn a_refused_add_sends_nothing_more() {
    let result = add(Some(NIM_ADD));
    assert!(
        matches!(result, Err(WindowError::Tray)),
        "the tray's refusal"
    );
    assert_eq!(taken(), [NIM_ADD], "no version and no removal");
}

#[test]
fn a_forgotten_icon_is_removed_once_and_never_again() {
    let tray = add(None).expect("an icon");
    assert_eq!(taken(), [NIM_ADD, NIM_SETVERSION], "added with its version");
    tray.forget();
    assert_eq!(taken(), [NIM_DELETE], "removed");
    tray.forget();
    assert!(
        matches!(send(&tray, tray.taskbar_created), TrayMessage::Seen),
        "no re-add once forgotten"
    );
    assert!(
        matches!(send(&tray, WM_NCDESTROY), TrayMessage::Seen),
        "the window's end"
    );
    drop(tray);
    assert_eq!(taken(), [], "nothing after the first removal");

    let kept = add(None).expect("an icon");
    assert_eq!(taken(), [NIM_ADD, NIM_SETVERSION], "added with its version");
    drop(kept);
    assert_eq!(
        taken(),
        [NIM_DELETE],
        "the drop removes an icon nobody forgot"
    );
}

#[test]
fn tray_menu_registration_is_terminal_across_explorer_restart_and_forget() {
    let tray = add(None).expect("first registration");
    let first = tray.registration.get();
    assert!(tray.registered(first));
    assert!(matches!(
        send(&tray, tray.taskbar_created),
        TrayMessage::ReAdded(Ok(()))
    ));
    assert!(
        !tray.registered(first),
        "a menu pick from before the restart is stale"
    );
    let second = tray.registration.get();
    assert!(tray.registered(second));
    tray.forget();
    assert!(
        !tray.registered(second),
        "the removed icon cannot deliver a menu pick"
    );
    assert_eq!(
        taken(),
        [NIM_ADD, NIM_SETVERSION, NIM_ADD, NIM_SETVERSION, NIM_DELETE]
    );
}

#[test]
fn a_context_menu_request_without_a_live_icon_never_uses_the_packed_point() {
    let tray = add(None).expect("a test registration without an Explorer icon");
    taken();
    assert!(matches!(
        tray.on_message(TRAY_MESSAGE, WPARAM(0x0014_FFF6), callback(WM_CONTEXTMENU)),
        TrayMessage::Seen
    ));
}

#[test]
fn a_context_menu_opens_at_the_icon_even_on_a_negative_coordinate_display() {
    let tray = add(None).expect("an icon");
    taken();
    assert!(matches!(
        tray.on_message_with_icon_rect(
            TRAY_MESSAGE,
            WPARAM(0x0014_FFF6),
            callback(WM_CONTEXTMENU),
            || Some(RECT {
                left: -80,
                top: -26,
                right: -60,
                bottom: -6
            }),
        ),
        TrayMessage::Menu([-80, -6])
    ));
}

#[test]
fn the_open_tray_menu_refuses_reentry_and_drops_a_pick_after_reregistration() {
    let tray = add(None).expect("an icon");
    taken();
    let destroyed = Cell::new(false);
    let pick = tray
        .with_menu(&destroyed, |live| {
            assert!(live());
            assert_eq!(
                tray.with_menu(&destroyed, |_| panic!("the second menu entered"))
                    .unwrap(),
                None
            );
            assert!(matches!(
                send(&tray, tray.taskbar_created),
                TrayMessage::ReAdded(Ok(()))
            ));
            assert!(!live());
            Ok(Some(TrayPick::Retry))
        })
        .unwrap();
    assert_eq!(pick, None, "a pick from the old icon must not dispatch");
    assert_eq!(
        tray.with_menu(&destroyed, |_| Ok(Some(TrayPick::Quit)))
            .unwrap(),
        Some(TrayPick::Quit),
        "the new icon may open its own menu"
    );
}

#[test]
fn the_icon_routes_only_its_own_messages() {
    let created = WM_APP + 0x200;
    let tray = add(None).expect("an icon");
    assert_eq!(taken(), [NIM_ADD, NIM_SETVERSION], "added with its version");
    let action = |event| tray.on_message(TRAY_MESSAGE, WPARAM(0x0014_FFF6), callback(event));
    for event in [NIN_SELECT, NIN_SELECT | NINF_KEY] {
        assert!(
            matches!(action(event), TrayMessage::Select([-10, 20])),
            "event {event:#x} activates the icon"
        );
    }
    assert!(
        matches!(action(WM_CONTEXTMENU), TrayMessage::Seen),
        "the secondary action needs a live icon rectangle to open the menu"
    );
    for event in [NIN_BALLOONSHOW, WM_MOUSEMOVE, WM_LBUTTONUP] {
        assert_eq!(
            route(TRAY_MESSAGE, callback(event), created),
            Route::Seen,
            "event {event:#x} opens nothing"
        );
    }
    assert_eq!(
        route(created, LPARAM(0), created),
        Route::ReAdd,
        "Explorer's restart"
    );
    assert_eq!(
        route(0, LPARAM(0), 0),
        Route::NotTray,
        "an unregistered restart message"
    );
    assert_eq!(
        route(WM_NCDESTROY, LPARAM(0), created),
        Route::Destroyed,
        "the window's end"
    );
    assert_eq!(
        route(WM_APP + 2, LPARAM(0), created),
        Route::NotTray,
        "the owner's"
    );

    assert!(
        matches!(send(&tray, WM_APP + 2), TrayMessage::NotTray),
        "the owner's message"
    );
    assert!(
        matches!(send(&tray, WM_NCDESTROY), TrayMessage::Seen),
        "the window's end"
    );
    assert_eq!(taken(), [NIM_DELETE], "forgotten while the window exists");
    assert!(matches!(action(NIN_SELECT), TrayMessage::Seen));
    drop(tray);
    assert_eq!(taken(), [], "and never removed again");
}

#[test]
fn explorer_restart_adds_the_icon_back_once() {
    let tray = add(None).expect("an icon");
    assert_ne!(tray.taskbar_created, 0, "Windows registered TaskbarCreated");
    assert_eq!(taken(), [NIM_ADD, NIM_SETVERSION], "added with its version");
    assert!(
        matches!(
            send(&tray, tray.taskbar_created),
            TrayMessage::ReAdded(Ok(()))
        ),
        "added back"
    );
    assert_eq!(
        taken(),
        [NIM_ADD, NIM_SETVERSION],
        "added back with its version"
    );
    REFUSE.set(Some(NIM_ADD));
    assert!(
        matches!(
            send(&tray, tray.taskbar_created),
            TrayMessage::ReAdded(Err(WindowError::Tray))
        ),
        "a refused re-add is reported"
    );
    assert_eq!(taken(), [NIM_ADD], "and adds nothing else");
    REFUSE.set(None);
    tray.forget();
    assert_eq!(taken(), [NIM_DELETE], "the icon still counted as added");
    assert!(
        matches!(send(&tray, tray.taskbar_created), TrayMessage::Seen),
        "no re-add once forgotten"
    );
    drop(tray);
    assert_eq!(taken(), [], "nothing after the removal");
}

#[test]
fn explorer_restores_the_last_status_word_not_the_initial_tooltip() {
    use windows::Win32::UI::Shell::NIM_MODIFY;

    fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        if message == NIM_MODIFY || message == NIM_ADD {
            let tip = data.szTip;
            let end = tip.iter().position(|&u| u == 0).expect("terminated");
            TIPS.with_borrow_mut(|tips| tips.push(String::from_utf16(&tip[..end]).expect("text")));
        }
        true
    }
    thread_local! { static TIPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }
    let tray = TrayIcon::add_with(owner(), HICON::default(), "Ready", notify).expect("installed");
    tray.set_tooltip("Needs you").expect("updated");
    assert!(matches!(
        send(&tray, tray.taskbar_created),
        TrayMessage::ReAdded(Ok(()))
    ));
    assert_eq!(TIPS.take(), ["Ready", "Needs you", "Needs you"]);
}

#[test]
fn a_swapped_icon_shows_now_and_on_explorers_re_add() {
    use windows::Win32::UI::Shell::{NIF_ICON, NIM_MODIFY};

    fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        if (message == NIM_ADD || message == NIM_MODIFY) && data.uFlags.contains(NIF_ICON) {
            SHOWN.with_borrow_mut(|shown| shown.push((message, data.hIcon.0.addr())));
        }
        true
    }
    thread_local! {
        static SHOWN: RefCell<Vec<(NOTIFY_ICON_MESSAGE, usize)>> = const { RefCell::new(Vec::new()) };
    }
    let icon = |handle| HICON(std::ptr::without_provenance_mut(handle));
    let tray = TrayIcon::add_with(owner(), icon(1), "Ready", notify).expect("installed");
    tray.set_icon(icon(2)).expect("swapped");
    assert!(matches!(
        send(&tray, tray.taskbar_created),
        TrayMessage::ReAdded(Ok(()))
    ));
    assert_eq!(SHOWN.take(), [(NIM_ADD, 1), (NIM_MODIFY, 2), (NIM_ADD, 2)]);
    tray.forget();
    assert!(
        tray.set_icon(icon(3)).is_err(),
        "no icon to swap once forgotten"
    );
    assert_eq!(SHOWN.take(), []);
}

#[test]
fn the_tray_kind_formats_as_fixed_text() {
    let error = WindowError::Tray;
    assert_eq!(
        format!("{error} {error:?}"),
        "the tray refused the icon Tray",
        "fixed text and the kind"
    );
}

#[test]
fn a_tray_icons_debug_never_shows_its_tooltip() {
    const SENTINEL: &str = "kumochi-tooltip-sentinel";
    REFUSE.set(None);
    let tray = TrayIcon::add_with(owner(), HICON::default(), SENTINEL, fake).expect("an icon");
    let shown = format!("{tray:?}");
    assert!(shown.starts_with("TrayIcon {"), "the icon's own Debug");
    assert!(!shown.contains(SENTINEL), "the tooltip reached Debug");
    let bytes = format!("{:?}", SENTINEL.as_bytes());
    assert!(
        !shown.contains(bytes.trim_start_matches('[').trim_end_matches(']')),
        "nor its bytes or UTF-16 units"
    );
}
