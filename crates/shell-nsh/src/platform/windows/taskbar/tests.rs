use super::*;
use TaskbarChoice::{Hidden, Shown};

const WINDOW: HWND = HWND(std::ptr::without_provenance_mut(1));
const OTHER: HWND = HWND(std::ptr::without_provenance_mut(2));
const RESTART: u32 = 0xc123;
const SHOW_ATTEMPT: TaskbarAttempt = TaskbarAttempt::new(1, 1, Shown);
const SHOW: Request = Request::Set(Shown, Some(SHOW_ATTEMPT));
const HIDE: Request = Request::Set(Hidden, None);

fn message(button: &Button, id: u32, value: u32) -> Reply {
    button.message(WINDOW, id, value, RESTART)
}

fn accept(button: &Button, op: Op) -> Result<(), WindowError> {
    let reply = match op {
        Op::Create => message(button, WM_NCCREATE, 0),
        Op::Destroy(hwnd) => button.message(hwnd, WM_NCDESTROY, 0, RESTART),
        Op::Hide(_) | Op::Show(_) => return Ok(()),
    };
    if reply != Reply::Default {
        return Err(WindowError::NotWin32);
    }
    Ok(())
}

fn shown() -> Button {
    let button = Button::default();
    button.apply(SHOW, |op| accept(&button, op)).unwrap();
    button
}

#[test]
fn activation_opens_chat_and_close_asks_before_quitting() {
    let button = shown();
    assert_eq!(
        message(&button, WM_ACTIVATE, 0x0001_0001),
        Reply::Pick(Pick::Open)
    );
    assert_eq!(message(&button, WM_ACTIVATE, 0x0001_0000), Reply::Default);
    assert_eq!(message(&button, WM_MOUSEACTIVATE, 0), Reply::NoActivate);
    assert_eq!(message(&button, WM_CLOSE, 0), Reply::Pick(Pick::Quit));
    for (command, expected) in [
        (SC_CLOSE, Reply::Pick(Pick::Quit)),
        (SC_MINIMIZE, Reply::Pick(Pick::Open)),
        (SC_RESTORE, Reply::Pick(Pick::Open)),
        (SC_MAXIMIZE, Reply::Consume),
        (SC_MOVE, Reply::Consume),
        (SC_SIZE, Reply::Consume),
        (0xF180, Reply::Default),
    ] {
        assert_eq!(message(&button, WM_SYSCOMMAND, command | 7), expected);
    }
    assert_eq!(button.message(WINDOW, 0, 0, 0), Reply::Default);
    assert_eq!(message(&button, RESTART, 0), Reply::Restart);
}

#[test]
fn dispatch_tells_the_pump_and_consumes_close_even_without_it() {
    let button = shown();
    assert_eq!(button.dispatch(WINDOW, WM_CLOSE, 0), Some(LRESULT(0)));
    assert_eq!(button.window.get(), Some(WINDOW));

    let (route, inbox) = async_channel::unbounded();
    binding::watch(route);
    assert_eq!(button.dispatch(WINDOW, WM_ACTIVATE, 1), Some(LRESULT(0)));
    assert_eq!(button.dispatch(WINDOW, WM_CLOSE, 0), Some(LRESULT(0)));
    assert!(matches!(
        inbox.try_recv(),
        Ok(NativeEvent::Picked(Pick::Open))
    ));
    assert!(matches!(
        inbox.try_recv(),
        Ok(NativeEvent::Picked(Pick::Quit))
    ));
    assert_eq!(
        inbox.try_recv().err(),
        Some(async_channel::TryRecvError::Empty)
    );

    inbox.close();
    assert_eq!(button.dispatch(WINDOW, WM_CLOSE, 0), Some(LRESULT(0)));
    assert_eq!(button.window.get(), Some(WINDOW));
}

#[test]
fn repeated_settings_are_inert_and_only_the_live_button_routes() {
    let button = shown();
    button.apply(SHOW, |_| unreachable!()).unwrap();
    assert_eq!(button.message(OTHER, WM_CLOSE, 0, RESTART), Reply::Consume);
    assert_eq!(
        button.message(OTHER, WM_NCDESTROY, 0, RESTART),
        Reply::Default
    );
    assert_eq!(message(&button, WM_CLOSE, 0), Reply::Pick(Pick::Quit));
    button.apply(HIDE, |op| accept(&button, op)).unwrap();
    button.apply(HIDE, |_| unreachable!()).unwrap();
    assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
    assert_eq!(message(&button, WM_ACTIVATE, 1), Reply::Consume);
    assert_eq!(message(&button, RESTART, 0), Reply::Consume);
}

#[test]
fn refused_create_or_show_leaves_no_button() {
    let button = Button::default();
    for refused in [Op::Create, Op::Show(WINDOW)] {
        let result = button.apply(SHOW, |op| {
            if op == refused {
                Err(WindowError::NotWin32)
            } else {
                accept(&button, op)
            }
        });
        assert!(matches!(result, Err(WindowError::NotWin32)), "{refused:?}");
        assert_eq!(button.window.get(), None);
        assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
    }
}

#[test]
fn destruction_inside_create_or_show_invalidates_even_a_successful_return() {
    for lost in [Op::Create, Op::Show(WINDOW)] {
        let button = Button::default();
        let result = button.apply(SHOW, |op| {
            accept(&button, op)?;
            if op == lost {
                message(&button, WM_NCDESTROY, 0);
            }
            Ok(())
        });
        assert!(matches!(result, Err(WindowError::NotWin32)), "{lost:?}");
        assert_eq!(button.window.get(), None);
        assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
    }
}

#[test]
fn failed_rollback_keeps_a_nonrouting_window_for_cleanup() {
    let button = Button::default();
    let result = button.apply(SHOW, |op| match op {
        Op::Create => accept(&button, op),
        Op::Show(_) | Op::Destroy(_) => Err(WindowError::NotWin32),
        Op::Hide(_) => unreachable!(),
    });
    assert!(matches!(result, Err(WindowError::NotWin32)), "add failed");
    assert_eq!(button.window.get(), Some(WINDOW));
    assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
    assert_eq!(message(&button, WM_ACTIVATE, 1), Reply::Consume);
    let removed = button.apply(HIDE, |_| Err(WindowError::NotWin32));
    assert!(
        matches!(removed, Err(WindowError::NotWin32)),
        "remove failed"
    );
    assert_eq!(message(&button, RESTART, 0), Reply::Consume);
    button.apply(HIDE, |op| accept(&button, op)).unwrap();
    assert_eq!(button.window.get(), None);
}

#[test]
fn destruction_during_restart_cannot_resurrect_or_replace_the_button() {
    let button = shown();
    let result = button.apply(Request::Restart, |op| {
        assert_eq!(op, Op::Hide(WINDOW));
        assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
        assert_eq!(message(&button, WM_SYSCOMMAND, SC_CLOSE), Reply::Consume);
        assert_eq!(message(&button, RESTART, 0), Reply::Consume);
        assert_eq!(message(&button, 0, 0), Reply::Default);
        message(&button, WM_NCDESTROY, 0);
        let nested = button.apply(SHOW, |_| unreachable!());
        assert!(
            matches!(nested, Err(WindowError::NotWin32)),
            "the outer turn still owns the slot"
        );
        Ok(())
    });
    assert!(matches!(result, Err(WindowError::NotWin32)), "window lost");
    assert_eq!(button.window.get(), None);
    assert_eq!(message(&button, WM_CLOSE, 0), Reply::Consume);
}

#[test]
fn another_explorer_restart_can_recover_a_refused_refresh() {
    for refused in [Op::Hide(WINDOW), Op::Show(WINDOW)] {
        let button = shown();
        let result = button.restarted(|op| {
            if op == refused {
                Err(WindowError::NotWin32)
            } else {
                accept(&button, op)
            }
        });
        assert!(
            matches!(
                result,
                Some(NativeEvent::TaskbarRefreshed(attempt, TaskbarRefresh::Refused))
                    if attempt == SHOW_ATTEMPT
            ),
            "{refused:?}"
        );
        assert_eq!(message(&button, WM_ACTIVATE, 1), Reply::Consume);
        assert_eq!(message(&button, RESTART, 0), Reply::Restart);
        let recovered = button.restarted(|op| accept(&button, op));
        assert!(matches!(
            recovered,
            Some(NativeEvent::TaskbarRefreshed(attempt, TaskbarRefresh::Restored))
                if attempt == SHOW_ATTEMPT
        ));
        assert_eq!(message(&button, WM_ACTIVATE, 1), Reply::Pick(Pick::Open));
    }
}
