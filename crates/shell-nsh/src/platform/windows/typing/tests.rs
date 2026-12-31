use std::cell::Cell;
use std::time::Duration;

use kumochi_shell_core::platform::presence::WindowError;
use kumochi_shell_core::platform::presence::focus::Foreground;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::surface::{Outcome, SurfaceId};
use windows::Win32::Foundation::HWND;

use super::super::binding::tests::{Window, panel_under};
use super::super::dock::tests::inside;
use super::menu::{Handoff, Menu};
use super::serving::{
    Active, Continuity, SERVING, Serving, departure, frame, hide, location, show,
};
use super::*;
use crate::platform::panel::serving::Claim;

/// A top-level window of the test's thread, 0x0 and shown without activation, as the pin
/// shows the panel.
fn shown() -> Window {
    let window = Window::top_level();
    shape::make_passive(window.0);
    presence::place(window.0, [0, 0, 0, 0]).expect("shown");
    window
}

/// An activation that counts its calls and takes nothing.
fn counted(tries: &Cell<u32>) -> impl Fn(HWND) -> Result<Option<Foreground>, WindowError> {
    move |_| {
        tries.set(tries.get() + 1);
        Ok(None)
    }
}

/// Serves `opening`; the tests have no dock to measure.
fn serve(opening: u64) {
    let frame = frame(opening, Position::Center, None);
    assert!(matches!(frame, Some(Ok(None))), "no dock");
}

fn hidden<const RESTORE: bool>(opening: u64) -> Option<bool> {
    hide(&TypingAsk::Hide {
        opening,
        restore: RESTORE,
    })
}

/// A window of another process: the desktop's, which every session has.
#[expect(unsafe_code, reason = "reads the desktop window's handle")]
fn other_process() -> HWND {
    // SAFETY: reads the desktop window's handle without acquiring it.
    let desktop = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() };
    let pid = kumochi_shell_core::platform::presence::focus::process_of(desktop);
    assert!(pid != 0 && pid != std::process::id(), "another process");
    desktop
}

#[test]
fn kumochis_own_dialog_over_the_panel_is_not_a_departure() {
    let (window, dialog, other) = (shown(), shown(), other_process());
    let _marker = panel_under(window.0);
    assert_eq!(
        location(window.0, dialog.0, None, Menu::Closed),
        Location::Transient,
        "the quit question or the pop-out in front keeps the panel"
    );
    assert_eq!(
        location(window.0, other, None, Menu::Closed),
        Location::Elsewhere(other.0.addr()),
        "another app in front is a departure"
    );
}

/// Whether `window` takes input, as Windows sets it on a dialog's owner.
#[expect(unsafe_code, reason = "blocks the test's own window as a dialog does")]
fn enable<const ON: bool>(window: &Window) {
    // SAFETY: the window is this thread's.
    let _was = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(window.0, ON) };
}

/// `opening` serves an activated `panel`, which a dialog blocks, and a window of ours over that
/// dialog has the front: the one Windows shows a download in.
fn downloading(opening: u64, panel: &Window) -> Window {
    serve(opening);
    let activated = show(opening, |_| Ok(None), || panel.0);
    assert_eq!(activated, Some(TypingEvent::Activated(opening)));
    enable::<false>(panel);
    let download = shown();
    let front = departure(opening, download.0, |_| panic!("nothing to take back"));
    assert_eq!(front, Some(Location::Transient));
    download
}

/// Windows puts another app in front as a download's window goes: after the pick ended, or with the
/// file window still open. What takes input then takes the front back, once. With nothing to take
/// it, or refused, it's a departure. Mutations: forget the download's window; try again; answer with
/// the blocked panel; take a discarded panel's front back.
#[test]
fn the_front_a_closed_download_gave_away_is_taken_back_once() {
    let untried = |_| panic!("nothing to take back");
    let other = other_process();
    let away = Some(Location::Elsewhere(other.0.addr()));
    let tried = Cell::new(None);
    let take = |window| {
        tried.set(Some(window));
        Ok(None)
    };
    let panel = shown();
    let marker = panel_under(panel.0);

    let download = downloading(1, &panel);
    enable::<true>(&panel);
    let still = departure(1, download.0, untried);
    assert_eq!(still, Some(Location::Transient), "it outlasts the pick");
    drop(download);
    assert_eq!(departure(1, other, take), Some(Location::Transient));
    assert_eq!(tried.take(), Some(panel.0));
    assert_eq!(departure(1, other, untried), away, "once");
    assert_eq!(hidden::<false>(1), Some(true));

    let dialog = Window::shown_over(panel.0);
    enable::<true>(&dialog);
    drop(downloading(2, &panel));
    assert_eq!(departure(2, other, take), Some(Location::Transient));
    assert_eq!(
        tried.take(),
        Some(dialog.0),
        "the file window is still open"
    );
    assert_eq!(hidden::<false>(2), Some(true));

    enable::<false>(&dialog);
    drop(downloading(3, &panel));
    assert_eq!(departure(3, other, untried), away, "nothing takes input");
    assert_eq!(hidden::<false>(3), Some(true));

    drop(downloading(4, &panel));
    enable::<true>(&panel);
    let refused = departure(4, other, |_| Err(WindowError::Activate));
    assert_eq!(refused, away, "refused");
    assert_eq!(hidden::<false>(4), Some(true));

    drop(downloading(5, &panel));
    enable::<true>(&panel);
    drop(marker);
    let gone = departure(5, other, untried);
    assert_eq!(gone, Some(Location::Elsewhere(0)), "no panel to return to");
}

/// The front is the user's once they switch while the download shows, whenever it closes, and once
/// Chat or another of our windows had it since. Mutations: remember the download past the first app
/// in front, past the panel, or past another window of ours.
#[test]
fn a_front_the_user_moved_is_never_taken_back() {
    let untried = |_| panic!("nothing to take back");
    let other = other_process();
    let away = Some(Location::Elsewhere(other.0.addr()));
    let panel = shown();
    let _marker = panel_under(panel.0);

    let download = downloading(1, &panel);
    enable::<true>(&panel);
    assert_eq!(departure(1, other, untried), away, "the user's switch");
    drop(download);
    assert_eq!(departure(1, other, untried), away, "it closed behind them");
    assert_eq!(hidden::<false>(1), Some(true));

    let menu = shown();
    for (opening, since, at) in [
        (2, panel.0, Location::Panel),
        (3, menu.0, Location::Transient),
    ] {
        let download = downloading(opening, &panel);
        enable::<true>(&panel);
        assert_eq!(departure(opening, since, untried), Some(at));
        drop(download);
        assert_eq!(departure(opening, other, untried), away);
        assert_eq!(hidden::<false>(opening), Some(true));
    }
}

#[test]
fn tray_departure_rechecks_the_confirmed_panel_not_just_the_process() {
    let (window, proxy) = (shown(), shown());
    let unrelated = other_process();
    let _marker = panel_under(window.0);
    let at = |front, menu| location(window.0, front, Some(proxy.0), menu);
    assert_eq!(
        at(window.0, Menu::Closed),
        Location::Panel,
        "focus restored"
    );
    assert_eq!(at(proxy.0, Menu::Open), Location::Transient, "tray menu");
    assert_eq!(
        at(window.0, Menu::Open),
        Location::Transient,
        "keep observing until the panel-owned menu closes"
    );
    assert_eq!(
        at(unrelated, Menu::Open),
        Location::Elsewhere(unrelated.0.addr()),
        "leaving through an unrelated foreground is still a departure"
    );
    assert_eq!(
        at(proxy.0, Menu::Closed),
        Location::Elsewhere(proxy.0.0.addr()),
        "menu gone"
    );
    assert_eq!(
        at(unrelated, Menu::Closed),
        Location::Elsewhere(unrelated.0.addr()),
        "another app"
    );
    assert_eq!(
        at(HWND::default(), Menu::Closed),
        Location::Unknown,
        "null is not a departure"
    );
    presence::hide(window.0).expect("hidden");
    assert_eq!(
        at(window.0, Menu::Closed),
        Location::Elsewhere(0),
        "an invisible field isn't active"
    );
    serve(1);
    let untried = |_| panic!("nothing to take back");
    assert_eq!(departure(2, unrelated, untried), None, "another opening");
    assert_eq!(hidden::<false>(1), Some(true));
    assert_eq!(departure(1, unrelated, untried), None, "retired");
}

#[test]
fn tray_menu_joins_the_secondary_press_but_not_an_unrelated_taskbar_visit() {
    let before = Instant::now();
    let until = before + Duration::from_nanos(1);
    let pressed = Menu::Pressed(until);
    assert!(
        pressed.keeps_taskbar(before, || false),
        "release-to-menu handoff"
    );
    assert!(
        !pressed.keeps_taskbar(until, || false),
        "an abandoned gesture expires"
    );
    assert!(
        pressed.keeps_taskbar(until, || true),
        "still physically held on this icon"
    );
    assert!(
        Menu::Closed.keeps_taskbar(until, || true),
        "Explorer took foreground before notifying the owner"
    );
    assert!(
        Menu::Open.keeps_taskbar(until, || false),
        "tracking the menu"
    );
    assert!(
        !Menu::Closed.keeps_taskbar(until, || false),
        "menu ended; the taskbar is not generally ours"
    );
}

#[test]
fn tray_menu_uses_the_proxy_after_an_app_switch_even_before_chat_settles() {
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let taskbar = HWND(std::ptr::without_provenance_mut(2));
    let other = HWND(std::ptr::without_provenance_mut(3));
    let is_tray = |w| w == taskbar;
    let mut active = Serving {
        claim: Claim::FieldConfirmed,
        held: Some(Active {
            window: panel,
            previous: None,
        }),
        ..Default::default()
    };
    active.extra.observe(panel, 1);
    active.extra.observe(taskbar, 2);
    assert!(active.owns_menu(panel, panel, is_tray));
    assert!(
        active.owns_menu(panel, taskbar, is_tray),
        "the explicit icon menu belongs to Chat"
    );
    assert!(
        !active.owns_menu(panel, other, is_tray),
        "only the normal proxy menu may borrow the new foreground"
    );
    assert!(
        !active.owns_menu(other, taskbar, is_tray),
        "a replaced HWND has no claim"
    );
    assert!(
        !Serving {
            claim: Claim::Tried,
            ..active
        }
        .owns_menu(panel, taskbar, is_tray),
        "no field confirmation yet"
    );
}

#[test]
fn tray_menu_continuity_is_lost_when_an_app_intervenes_before_explorer() {
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let app = HWND(std::ptr::without_provenance_mut(2));
    let explorer = HWND(std::ptr::without_provenance_mut(3));
    let is_tray = |w| w == explorer;
    let mut serving = Serving {
        opening: 7,
        claim: Claim::FieldConfirmed,
        held: Some(Active {
            window: panel,
            previous: None,
        }),
        extra: Continuity {
            handoff: Handoff::new(30),
            ..Continuity::default()
        },
    };
    assert!(serving.owns_menu(panel, panel, is_tray));
    serving.extra.observe(panel, 29);
    serving.extra.observe(explorer, 30);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "queued events from an earlier opening are not evidence"
    );
    serving.extra.observe(panel, 31);
    serving.extra.observe(app, 32);
    assert!(!serving.owns_menu(panel, app, is_tray));
    serving.extra.observe(explorer, 32);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "Chat → app → Explorer is not a direct transfer from Chat, even before the two departure samples"
    );
    serving.extra.observe(panel, 34);
    serving.extra.observe(HWND::default(), 35);
    serving.extra.observe(explorer, 36);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "unknown breaks continuity too"
    );
    serving.extra.observe(panel, 37);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "a live taskbar sample alone cannot supply the missing event"
    );
    serving.extra.observe(explorer, 38);
    assert!(
        serving.owns_menu(panel, explorer, is_tray),
        "the next witnessed direct handoff qualifies"
    );
}

#[test]
fn tray_menu_ignores_terminal_picks_from_a_retired_opening_or_icon() {
    use kumochi_shell_core::platform::presence::TrayPick;
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let opened = Serving {
        opening: 8,
        held: Some(Active {
            window: panel,
            previous: None,
        }),
        claim: Claim::FieldConfirmed,
        extra: Continuity {
            menu: Menu::Open,
            ..Continuity::default()
        },
    };
    let finish = |ticket, live: bool| {
        menu::finish_menu(ticket, panel, live.then_some(Ok(Some(TrayPick::Quit))))
            .expect("a menu pick")
    };
    SERVING.set(Some(opened));
    assert_eq!(
        finish(7, true),
        None,
        "the same HWND now serves a different opening"
    );
    assert_eq!(
        finish(8, true),
        Some(TrayPick::Quit),
        "its current menu was not disturbed"
    );
    assert_eq!(finish(8, true), None, "once only");
    SERVING.set(Some(opened));
    assert_eq!(
        finish(8, false),
        None,
        "the icon or panel retired inside the nested loop"
    );
    assert_eq!(finish(8, true), None, "a stale answer stays dropped");
    SERVING.set(None);
    assert_eq!(finish(8, true), None, "quit retired the opening");
}

#[test]
fn an_opening_activates_once() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    serve(1);
    let activated = Some(TypingEvent::Activated(1));
    assert_eq!(show(1, counted(&tries), || window.0), activated);
    let again = show(1, counted(&tries), || window.0);
    assert_eq!(again, Some(TypingEvent::Shown(1)), "once");
    assert_eq!(tries.get(), 1);
}

#[test]
fn foreground_transaction_refuses_a_mouse_active_window_before_sampling_the_front() {
    let window = Window::top_level();
    presence::place(window.0, [0, 0, 0, 0]).expect("shown");
    let _marker = panel_under(window.0);
    serve(1);
    let tries = Cell::new(0);
    assert_eq!(
        show(1, counted(&tries), || window.0),
        Some(TypingEvent::Refused(1))
    );
    assert_eq!(
        tries.get(),
        0,
        "a click could already have replaced the foreground"
    );
}

#[test]
fn foreground_transaction_returns_only_from_the_verified_panel_that_still_owns_focus() {
    // These handles are identity tokens only; no OS call ever receives them.
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let other = HWND(std::ptr::without_provenance_mut(2));
    let held = Active {
        window: panel,
        previous: None,
    };
    assert_eq!(held.returns_to(Some(panel), panel), Some(panel));
    assert_eq!(
        held.returns_to(Some(panel), other),
        None,
        "the user switched away"
    );
    assert_eq!(
        held.returns_to(Some(other), other),
        None,
        "a replacement marker is not the acquired window"
    );
    assert_eq!(
        held.returns_to(None, panel),
        None,
        "a discarded window no longer proves ownership"
    );
}

#[test]
fn foreground_transaction_a_reopen_waits_for_the_deferred_native_retirement() {
    let active = HWND(std::ptr::without_provenance_mut(1));
    SERVING.set(Some(Serving {
        opening: 1,
        claim: Claim::Tried,
        held: Some(Active {
            window: active,
            previous: None,
        }),
        ..Default::default()
    }));
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    assert_eq!(
        inside(surface, HWND::default(), Outcome::Done, || assert_eq!(
            hidden::<true>(1),
            None
        )),
        Outcome::Done
    );
    assert!(
        frame(2, Position::Center, None).is_none(),
        "the next frame cannot replace the unretired claim"
    );
    assert_eq!(
        hidden::<true>(1),
        Some(true),
        "rollback still owns the first ticket"
    );
    serve(2);
    assert_eq!(hidden::<false>(2), Some(true));
}

#[test]
fn an_activation_that_asks_again_inside_it_is_not_repeated() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    let inner = Cell::new(None);
    serve(1);
    let reentered = |hwnd| {
        assert_eq!(
            hidden::<true>(1),
            None,
            "retirement waits for the saved foreground"
        );
        assert!(
            frame(2, Position::Center, None).is_none(),
            "a superseding ticket cannot erase an in-flight claim"
        );
        inner.set(show(1, counted(&tries), || window.0));
        counted(&tries)(hwnd)
    };
    let activated = Some(TypingEvent::Activated(1));
    assert_eq!(show(1, reentered, || window.0), activated);
    assert_eq!(inner.take(), Some(TypingEvent::Shown(1)), "latched before");
    assert_eq!(tries.get(), 1);
}

#[test]
fn the_field_is_offered_only_once_the_panel_is_read_back_in_front() {
    let window = shown();
    let _marker = panel_under(window.0);
    serve(1);
    let refused = show(1, |_| Ok(None), HWND::default);
    assert_eq!(refused, Some(TypingEvent::Refused(1)), "not in front");
    serve(2);
    let refused = show(2, |_| Err(WindowError::Activate), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(2)), "kept out");
    serve(3);
    let activated = show(3, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(3)));
}

#[test]
fn an_unidentified_or_hidden_panel_is_refused() {
    let window = Window::top_level();
    let tries = Cell::new(0);
    serve(1);
    let refused = show(1, counted(&tries), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(1)), "no marker");
    let _marker = panel_under(window.0);
    serve(2);
    let refused = show(2, counted(&tries), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(2)), "not shown");
    assert_eq!(tries.get(), 0, "never activated");
}

#[test]
fn an_older_openings_asks_do_nothing() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    serve(1);
    serve(2);
    let stale = show(1, counted(&tries), || window.0);
    assert_eq!(stale, Some(TypingEvent::Shown(1)));
    assert_eq!(hidden::<true>(1), Some(false));
    assert_eq!(tries.get(), 0, "never activated for the older one");
    let activated = Some(TypingEvent::Activated(2));
    assert_eq!(show(2, counted(&tries), || window.0), activated);
    assert_eq!(hidden::<false>(2), Some(true));
    assert_eq!(hidden::<false>(2), Some(false), "served once");
}

#[test]
fn a_typing_ask_inside_a_dock_turn_waits_for_it() {
    let window = shown();
    let _marker = panel_under(window.0);
    let dock = Window::top_level();
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    let turn = inside(surface, dock.0, Outcome::Done, || {
        assert!(frame(1, Position::Center, None).is_none());
        assert_eq!(show(1, |_| Ok(None), || window.0), None);
        assert_eq!(hidden::<false>(1), None);
    });
    assert_eq!(turn, Outcome::Done);
    serve(1);
    let activated = show(1, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(1)));
    assert_eq!(hidden::<false>(1), Some(true));
}

#[test]
fn a_restoring_hide_inside_a_dock_turn_waits_with_the_panel_still_serving() {
    let window = shown();
    let _marker = panel_under(window.0);
    let dock = Window::top_level();
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    serve(1);
    let activated = show(1, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(1)));
    let turn = inside(surface, dock.0, Outcome::Done, || {
        assert_eq!(hidden::<true>(1), None);
    });
    assert_eq!(turn, Outcome::Done);
    assert!(
        presence::shown(window.0),
        "the deferred hide leaves the panel up"
    );
    assert_eq!(
        SERVING
            .get()
            .and_then(|s| s.held?.returns_to(binding::panel(), window.0)),
        Some(window.0),
        "the panel can still hand the foreground back"
    );
    assert_eq!(hidden::<true>(1), Some(true));
    assert!(SERVING.get().is_none());
}

/// Tab selects the whole draft it reaches, as Windows' dialogs do. Mutation: let each letter typed
/// over it be an undo of its own.
#[test]
#[expect(unsafe_code, reason = "sends keys to the test's own window")]
fn a_draft_typed_over_after_tab_comes_back_with_one_undo() {
    use std::sync::Mutex;
    use std::time::Instant;

    use nsh_core::element::{Root, input};
    use nsh_core::prelude::{IntoElement, ParentElement, Styled, component, px, view};
    use nsh_platform_windows::{App, AppOptions, AppView};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SetFocus, SetKeyboardState, VK_CONTROL, VK_SHIFT, VK_TAB, VK_Z,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNORMAL, SendMessageW, ShowWindow,
        WM_CHAR, WM_KEYDOWN,
    };

    const DRAFT: &str = "one\ntwo\nthree";
    /// What the draft and the one-line field last said they hold.
    static HELD: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);

    fn holds(field: usize, text: &str) {
        HELD.lock().expect("held")[field] = text.replace("\r\n", "\n").replace('\r', "\n");
    }

    #[component]
    fn Fields() -> impl IntoElement {
        view()
            .child(
                input()
                    .multiline(true)
                    .default_value(DRAFT.to_owned())
                    .w(px(200.0))
                    .h(px(80.0))
                    .on_change(|text: &str| holds(0, text)),
            )
            .child(
                input()
                    .auto_focus(true)
                    .w(px(200.0))
                    .h(px(30.0))
                    .on_change(|text: &str| holds(1, text)),
            )
    }

    let run = |shift: bool| {
        let view = AppView::new(None, AppOptions::default()).expect("a window");
        let window = view.hwnd();
        let send = |message, key: u16| {
            // SAFETY: a key for this test's own window, on its thread.
            unsafe { SendMessageW(window, message, Some(WPARAM(key.into())), Some(LPARAM(1))) };
        };
        let held = |modifier: Option<u16>| {
            let mut keys = [0; 256];
            if let Some(key) = modifier {
                keys[usize::from(key)] = 0x80;
            }
            // SAFETY: the calling thread's own view of the keyboard.
            unsafe { SetKeyboardState(&keys) }.expect("set");
        };
        let until = |field: usize, text: &str, mut retry: Box<dyn FnMut() + '_>| {
            let end = Instant::now() + Duration::from_secs(10);
            while !HELD.lock().expect("held")[field].contains(text) {
                assert!(Instant::now() < end, "{text:?}: {HELD:?}, shift {shift}");
                retry();
                let mut message = MSG::default();
                // SAFETY: takes this thread's own messages into a local.
                while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    // SAFETY: the message just taken.
                    unsafe { DispatchMessageW(&raw const message) };
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        view.load(App::Rust(Root::new::<Fields>(|| ())));
        // SAFETY: shows and activates this test's own window.
        let _was_visible = unsafe { ShowWindow(window, SW_SHOWNORMAL) };
        // SAFETY: the focus goes to this thread's own window.
        unsafe { SetFocus(Some(window)) }.ok();
        until(1, "k", Box::new(|| send(WM_CHAR, u16::from(b'k'))));
        held(shift.then_some(VK_SHIFT.0));
        send(WM_KEYDOWN, VK_TAB.0);
        held(None);
        for letter in *b"xyz" {
            send(WM_CHAR, letter.into());
        }
        until(0, "xyz", Box::new(|| ()));
        assert_eq!(HELD.lock().expect("held")[0], "xyz", "all was selected");
        held(Some(VK_CONTROL.0));
        send(WM_KEYDOWN, VK_Z.0);
        held(None);
        until(0, DRAFT, Box::new(|| ()));
        assert_eq!(HELD.lock().expect("held")[0], DRAFT);
        view.stop();
        HELD.lock().expect("held").fill(String::new());
    };
    // Each on a thread of its own, for its own keyboard state.
    for shift in [false, true] {
        std::thread::spawn(move || run(shift))
            .join()
            .expect("the run passes");
    }
}
