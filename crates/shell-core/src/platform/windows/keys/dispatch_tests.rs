//! The dispatcher's seams and the cases the moved tests don't reach. None registers anything.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use kumochi_protocol::message::ShortcutChord;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{WM_HOTKEY, WM_INPUT};

use super::tests::{TestWindow, raw};
use super::{EscapeHotkey, EventTime, Keys, KeysError};
use crate::escape::SpeechEscapeOwner;
use crate::input::{Edge, Event, Key, PhysicalKey};

#[test]
fn a_default_deadline_delivers_a_sided_key_sample() {
    let keys = Keys::default();
    let sampled = Rc::new(Cell::new(false));
    let seen = Rc::clone(&sampled);
    assert!(
        keys.deliver
            .set(Box::new(move |event, at| {
                seen.set(event == Event::Deadline && at.default_down.is_some());
                None
            }))
            .is_ok()
    );
    keys.on_message(
        HWND::default(),
        super::WM_TIMER,
        WPARAM(super::DEADLINE_TIMER),
        LPARAM(0),
    );
    assert!(sampled.get());
}

#[test]
fn wm_input_always_goes_on_to_def_window_proc() {
    let keys = Keys::default();
    let proxy = || keys.on_message(HWND::default(), WM_INPUT, WPARAM(0), LPARAM(0));
    assert!(!proxy(), "unarmed");
    assert!(keys.deliver.set(Box::new(|_, _| None)).is_ok());
    assert!(!proxy(), "armed");
}

#[test]
fn an_uncertain_escape_release_stays_refused_after_a_clean_pair() {
    let keys = Keys::default();
    let lease = EscapeHotkey::register_with_talk_keys(HWND::default(), &keys).unwrap();
    keys.escapes.retire(lease.3, lease.1, || false);
    let up = super::RI_KEY_BREAK;
    for (make, flags) in [(0x1D, 0), (0x38, 0), (0x1D, up), (0x38, up)] {
        assert_eq!(raw(&keys, 1, make, flags).unwrap().0, Event::Reset);
    }
    assert!(!keys.escape_trusted());
    assert!(matches!(
        EscapeHotkey::register_with_talk_keys(HWND::default(), &keys),
        Err(KeysError::EscapeLease)
    ));
}

#[test]
fn a_loss_forgets_another_devices_held_modifier_and_a_language_change_keeps_it() {
    let down = Event::Key {
        key: Key::ChordFirst,
        edge: Edge::Down,
    };
    let suspend = usize::try_from(super::PBT_APMSUSPEND).unwrap();
    for (message, wparam, second) in [
        (super::WM_WTSSESSION_CHANGE, 0, down),
        (super::DESKTOP_SWITCHED, 0, down),
        (super::WM_NCDESTROY, 0, down),
        (super::WM_POWERBROADCAST, suspend, down),
        (super::WM_INPUTLANGCHANGE, 0, Event::Reset),
    ] {
        let keys = Keys::default();
        assert_eq!(raw(&keys, 1, 0x1D, 0).unwrap().0, down);
        keys.on_message(HWND::default(), message, WPARAM(wparam), LPARAM(0));
        assert_eq!(
            raw(&keys, 2, 0x1D, 0).unwrap().0,
            second,
            "message {message:#x}"
        );
    }
}

#[test]
fn a_plain_escape_is_the_panels_only_for_a_live_window_with_a_panel_in_front() {
    let live = HWND(std::ptr::without_provenance_mut(1));
    let panel: fn() -> bool = || true;
    let outside: fn() -> bool = || false;
    for (owns, hwnd, owner) in [
        (panel, live, SpeechEscapeOwner::Panel),
        (outside, live, SpeechEscapeOwner::Outside),
        (panel, HWND::default(), SpeechEscapeOwner::Outside),
    ] {
        let keys = Keys::new(owns, None);
        let seen = Rc::new(Cell::new(None));
        let record = Rc::clone(&seen);
        assert!(
            keys.deliver
                .set(Box::new(move |event, at| {
                    record.set(Some((event, at.speech_escape_owner)));
                    None
                }))
                .is_ok()
        );
        keys.escapes.plain_id.set(7);
        assert!(keys.on_message(hwnd, WM_HOTKEY, WPARAM(7), LPARAM(0)));
        assert_eq!(seen.get(), Some((Event::Escape, owner)));
    }
}

#[test]
fn a_focused_picker_takes_either_registered_escape_without_releasing_the_hold() {
    use crate::input::TalkHeld;
    use crate::platform::screen_watch::{self, Changed};

    let live = HWND(std::ptr::without_provenance_mut(1));
    let keys = Keys::new(|| true, None).with_dismiss_escape(|| Some(13));
    let seen = Rc::new(Cell::new(None));
    let record = Rc::clone(&seen);
    assert!(
        keys.deliver
            .set(Box::new(move |event, at| {
                record.set(Some((event, at.dismiss_escape)));
                None
            }))
            .is_ok()
    );
    keys.escapes.plain_id.set(7);
    keys.escapes.talk.set(5);
    let changed = Changed::default();
    screen_watch::arm(
        changed.clone(),
        std::sync::Arc::new(|| ()),
        TalkHeld::default(),
    );
    for key in [7, 5] {
        assert!(keys.on_message(live, WM_HOTKEY, WPARAM(key), LPARAM(0)));
        assert_eq!(seen.replace(None), Some((Event::Escape, Some(13))));
        assert_eq!(keys.escapes.talk.get(), 5);
    }
    screen_watch::disarm();
    assert!(!changed.is_set(), "the real Esc handoff spared the watch");
}

/// A talk key that comes up after the release but before the watch starts is a fresh press the next
/// time. One down all along only repeats, which Windows sends as more presses, and stays the hold's.
/// Each on the first keyboard and on a second one. Mutation: start with the release's keys.
#[test]
fn a_talk_key_that_came_up_before_the_watch_started_counts_at_its_next_press() {
    use crate::input::TalkHeld;
    use crate::platform::screen_watch::disarm;
    use crate::platform::screen_watch::rule::tests::{heard_for_test, watch};

    const F6: u16 = 0x40;
    let up = super::RI_KEY_BREAK;
    for (keyboard, came_up) in [(1, true), (1, false), (2, true), (2, false)] {
        let keys = Keys::default();
        let hear = |keyboard, make, flags| {
            let (event, _) = raw(&keys, keyboard, make, flags).expect("a key");
            heard_for_test(event);
            event
        };
        hear(1, 0x1E, 0);
        hear(1, 0x1E, up);
        hear(keyboard, 0x1D, 0);
        let pressed = hear(keyboard, F6, 0);
        let Event::Key {
            key: Key::Other(f6),
            ..
        } = pressed
        else {
            panic!("F6 is no default talk key: {pressed:?}");
        };
        hear(keyboard, 0x1D, up);
        let released = TalkHeld([Some(f6), None, None, None]);
        if came_up {
            hear(keyboard, F6, up);
        }
        let (changed, _wakes) = watch(keys.still_down(released));
        hear(keyboard, F6, 0);
        disarm();
        assert_eq!(changed.is_set(), came_up, "keyboard {keyboard}");
    }
}

#[test]
fn raw_escape_dispatch_passes_through_only_when_the_picker_does_not_own_it() {
    use crate::input::PhysicalKey;

    let live = HWND(std::ptr::without_provenance_mut(1));
    for (owns_escape, expected) in [
        (true, None),
        (
            false,
            Some(Event::Key {
                key: Key::Escape(PhysicalKey::new(1).unwrap()),
                edge: Edge::Down,
            }),
        ),
    ] {
        let front: fn() -> bool = if owns_escape { || true } else { || false };
        let keys = Keys::new(front, None).with_dismiss_escape(|| Some(13));
        let seen = Rc::new(Cell::new(None));
        let record = Rc::clone(&seen);
        assert!(
            keys.deliver
                .set(Box::new(move |event, _| {
                    record.set(Some(event));
                    None
                }))
                .is_ok()
        );
        assert!(!keys.message(live, WM_INPUT, WPARAM(0), LPARAM(0), |_| {
            Ok(Some((
                super::HANDLE(std::ptr::without_provenance_mut(1)),
                super::RAWKEYBOARD {
                    MakeCode: 1,
                    ..Default::default()
                },
            )))
        }));
        assert_eq!(seen.get(), expected);
    }
}

/// Mutations: arm what the ordinary delivery would; leave the shortcut's epoch.
#[test]
fn a_claimed_plain_escape_retires_the_deadline_without_ordinary_delivery() {
    let window = TestWindow::new();
    let keys = Keys::default();
    let ordinary = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&ordinary);
    assert!(
        keys.deliver
            .set(Box::new(move |event, _| {
                heard.borrow_mut().push(event);
                None
            }))
            .is_ok()
    );
    let now = Instant::now();
    let due = now + Duration::from_secs(60);
    keys.arm(window.0, Some(due), now);
    assert_eq!(keys.deadline.get(), Some(due));
    let cancelled = Cell::new(0);

    keys.on_claimed_plain_escape(window.0, |_| cancelled.set(cancelled.get() + 1));

    assert_eq!(cancelled.get(), 1);
    assert_eq!(keys.deadline.get(), None);
    assert_eq!(keys.shortcut_epoch(), 1);
    assert!(ordinary.borrow().is_empty());

    keys.escapes.plain_id.set(7);
    assert!(keys.on_message(window.0, WM_HOTKEY, WPARAM(7), LPARAM(0)));
    assert_eq!(keys.shortcut_epoch(), 2);
    assert_eq!(*ordinary.borrow(), [Event::Escape]);
}

#[test]
fn a_second_arm_on_the_thread_is_refused_before_it_registers() {
    let keys = Keys::default();
    super::PROXY.set(HWND(std::ptr::without_provenance_mut(1)));
    let armed = super::arm(HWND::default(), &keys, Box::new(|_, _| None));
    super::PROXY.set(HWND::default());
    assert!(matches!(armed, Err(KeysError::Armed)));
    assert!(keys.deliver.get().is_none());
}

#[test]
fn a_talk_escape_is_given_back_only_after_its_event_is_delivered() {
    let window = TestWindow::new();
    let up = Event::Key {
        key: Key::ChordFirst,
        edge: Edge::Up,
    };
    for (event, delivered) in [
        (Event::Reset, vec![(Event::Reset, true)]),
        (up, vec![(up, true), (Event::Reset, false)]),
    ] {
        let keys = Keys::default();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (record, escapes) = (Rc::clone(&seen), Rc::clone(&keys.escapes));
        assert!(
            keys.deliver
                .set(Box::new(move |event, _| {
                    record.borrow_mut().push((event, !escapes.uncertain.get()));
                    None
                }))
                .is_ok()
        );
        // Never registered, so giving it back fails and the release is uncertain.
        keys.escapes.talk.set(5);
        keys.forward(window.0, event, None, EventTime::new(Instant::now()));
        assert_eq!(*seen.borrow(), delivered);
        assert!(!keys.escape_trusted());
    }
}

/// A hotkey names a chord's modifiers once each, whichever side. Mutations: read left keys alone;
/// drop one.
#[test]
fn a_custom_chord_s_escape_has_its_modifiers_whichever_side() {
    use super::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};
    for (modifiers, expected) in [
        (1, MOD_CONTROL),
        (2, MOD_CONTROL),
        (1 | 2, MOD_CONTROL),
        (4, MOD_ALT),
        (4 | 32, MOD_ALT | MOD_SHIFT),
        (16 | 128, MOD_SHIFT | MOD_WIN),
        (1 | 4 | 64, MOD_CONTROL | MOD_ALT | MOD_WIN),
    ] {
        let chord = ShortcutChord::new(modifiers, Some(6)).unwrap();
        assert_eq!(super::modifiers(chord), expected | MOD_NOREPEAT);
    }
}

/// The edges that retire the default's Esc, a held function key's repeat among them, leave a
/// custom chord's held. Its press resets the keys, and one queued behind its give-back is nobody's.
/// Mutations: hold it as the default's; don't hear its press; reuse the default's id.
#[test]
fn a_custom_chord_s_escape_is_held_until_its_hold_gives_it_back() {
    let keys = Keys::default();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    assert!(
        keys.deliver
            .set(Box::new(move |event, _| {
                record.borrow_mut().push(event);
                None
            }))
            .is_ok()
    );
    let chord = ShortcutChord::new(4, Some(6)).unwrap();
    let lease = EscapeHotkey::register_with_chord(HWND::default(), &keys, chord).unwrap();
    let press = usize::try_from(lease.1).unwrap();
    let repeat = Event::Key {
        key: Key::Other(PhysicalKey::new(0x40).unwrap()),
        edge: Edge::Down,
    };
    let up = Event::Key {
        key: Key::ChordSecond,
        edge: Edge::Up,
    };
    for event in [repeat, up] {
        let at = EventTime::new(Instant::now());
        keys.forward(HWND::default(), event, None, at);
    }
    let fire = || keys.on_message(HWND::default(), WM_HOTKEY, WPARAM(press), LPARAM(0));
    assert!(fire());
    assert_eq!(seen.take(), [repeat, up, Event::Reset]);
    drop(lease);
    assert!(!fire());
    assert_eq!(seen.take(), []);
    assert!(keys.escape_trusted());
}
