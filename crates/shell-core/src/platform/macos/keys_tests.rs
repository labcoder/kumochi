//! The Mac's keyboard clock, the re-arm read the gesture recovers through, and the grant the tap
//! is made under.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::message::GestureId;

use super::{
    Flags, KeysRefused, MacKeys, Port, Raw, Scope, Tap, admit, exact, keyboard_ticks, unanswered,
};
use crate::input::hold::{Fence, Intent};
use crate::input::shortcut::{self, Wants};
use crate::input::{Edge, Event, Key, NativeKeys, PhysicalKey, TalkHeld};
use crate::platform::delivery::{EventTime, Refusal};
use crate::platform::mac_focused::{Focused, Seen};
use crate::platform::microphone::CollectionGate;

#[test]
fn the_keyboard_clock_is_nonzero_and_counts_nanoseconds() {
    let before = keyboard_ticks();
    std::thread::sleep(Duration::from_millis(5));
    let after = keyboard_ticks();
    assert_ne!(before, 0, "0 is the unread stamp no readiness check admits");
    assert!(
        after - before >= 5_000_000,
        "5 ms apart is at least 5,000,000 ticks: {before} then {after}"
    );
}

#[test]
fn a_clean_chord_after_a_reset_or_esc_re_arms_the_gesture() {
    for stop in [Event::Reset, Event::Escape] {
        let mut fence = Fence::new(CollectionGate::default());
        let mut gesture = NativeKeys::default();
        let start = Instant::now();
        let at = EventTime::new(start).with_keyboard_read(Ok);
        assert_eq!(at.recovery_time(), Ok(start), "the Mac's layout is current");
        fence.reduce_with_keyboard_read(&mut gesture, stop, start, None, || Some(1), || None);
        assert!(gesture.blocked(), "{stop:?} blocks the gesture");
        let mut press = |key, queued| {
            fence.reduce_with_keyboard_read(
                &mut gesture,
                Event::Key {
                    key,
                    edge: Edge::Down,
                },
                start,
                Some(queued),
                || Some(1),
                || at.recovery_time().ok(),
            )
        };
        press(Key::ChordFirst, 10);
        let delivery = press(Key::ChordSecond, 20);
        assert!(
            matches!(
                delivery.intents,
                [Some(Intent::Warm(GestureId(1))), None, None]
            ),
            "after {stop:?} the chord warms the next hold"
        );
        assert!(!gesture.blocked());
    }
}

/// Without the grant nothing is made, since a tap made then may prompt. Mutation: make the tap
/// first.
#[test]
fn without_the_grant_the_tap_is_never_made() {
    let mut made = 0;
    let refused = admit(
        || false,
        || {
            made += 1;
            Ok(())
        },
    );
    assert_eq!((refused, made), (Err(KeysRefused::NotGranted), 0));
    let failed = admit::<()>(
        || true,
        || {
            made += 1;
            Err(KeysRefused::Tap)
        },
    );
    assert_eq!((failed, made), (Err(KeysRefused::Tap), 1));
}

/// The re-arm read passes only the exact chord, and refuses anything else as the chord check.
/// Mutation: refuse as unread.
#[test]
fn the_re_arm_read_refuses_anything_but_the_exact_chord_as_the_chord() {
    let chord = Flags(0x9);
    assert!(exact(|_| false, chord).is_ok());
    assert_eq!(exact(|keycode| keycode == 0, chord), Err(Refusal::Chord));
    assert_eq!(exact(|_| false, Flags(0x1)), Err(Refusal::Chord));
    assert_eq!(Refusal::Chord.line(), "rearm refused check=chord");
}

/// What the keys delivered, and each time they told `lost`, in order.
type Log = Rc<RefCell<Vec<Result<Event, KeysRefused>>>>;

/// Keys with no tap, timer or observer, logging to `log`.
fn logged(log: &Log) -> Rc<Tap> {
    let (delivered, lost) = (Rc::clone(log), Rc::clone(log));
    Tap::new(
        Box::new(move |event, _| {
            delivered.borrow_mut().push(Ok(event));
            None
        }),
        Box::new(move |why| lost.borrow_mut().push(Err(why))),
        Flags(0),
        Box::new(|| true),
        || false,
    )
}

#[test]
fn a_lost_release_does_not_swallow_the_next_pair_of_flag_changes() {
    let gate = CollectionGate::default();
    let fence = RefCell::new(Fence::new(gate.clone()));
    let state = RefCell::new(NativeKeys::default());
    let sampled = Rc::new(Cell::new(None));
    let read = Rc::clone(&sampled);
    let tap = Tap::new(
        Box::new(move |event, at| {
            read.set(at.default_down);
            let mut keys = state.borrow_mut();
            let at = at.with_keyboard_read(Ok);
            let result = fence
                .borrow_mut()
                .reduce_native(&mut keys, event, at, || Some(1));
            for intent in result.intents.into_iter().flatten() {
                if let Intent::Recognized { generation, .. } = intent {
                    generation.unwrap().discard_unstarted().unwrap();
                }
            }
            keys.deadline()
        }),
        Box::new(|_| unreachable!()),
        Flags(0),
        Box::new(|| true),
        || true,
    );
    let press = |now| {
        for (keycode, flags) in [(59, 1), (55, 9)] {
            let raw = Raw::FlagsChanged {
                keycode,
                flags: Flags(flags),
                posted: false,
            };
            tap.dispatch(raw, Some(2), now, || false, || unreachable!());
        }
        tap.deadline
            .get()
            .expect("the second edge starts the chord")
    };
    let tick = |at, flags| {
        tap.dispatch(Raw::Deadline, None, at, || false, || Flags(flags));
        tap.deadline.get()
    };
    let check = tick(press(Instant::now()), 9).unwrap();
    assert_eq!(gate.latest(), 1);
    let last = tick(check, 1).unwrap();
    assert_eq!(sampled.get(), Some([true, false]));
    assert_eq!(tick(last, 0), None);
    tick(press(last), 9);
    assert_eq!(gate.latest(), 2);
}

/// The default chord through keys with no tap: each raw event goes through the decoder, the fence
/// and the gesture. Gives the keys and, for each hold that ended, whether it was cancelled.
fn held() -> (Rc<Tap>, Rc<RefCell<Vec<bool>>>) {
    let fence = RefCell::new(Fence::new(CollectionGate::default()));
    let state = RefCell::new(NativeKeys::default());
    let ends: Rc<RefCell<Vec<bool>>> = Rc::default();
    let log = Rc::clone(&ends);
    let tap = Tap::new(
        Box::new(move |event, at| {
            let mut keys = state.borrow_mut();
            let at = at.with_keyboard_read(Ok);
            let result = fence
                .borrow_mut()
                .reduce_native(&mut keys, event, at, || Some(1));
            for intent in result.intents.into_iter().flatten() {
                match intent {
                    Intent::Recognized { generation, .. } => {
                        generation.unwrap().discard_unstarted().unwrap();
                    }
                    Intent::End { cancelled, .. } => log.borrow_mut().push(cancelled),
                    _ => {}
                }
            }
            keys.deadline()
        }),
        Box::new(|_| unreachable!()),
        Flags(0),
        Box::new(|| true),
        || true,
    );
    (tap, ends)
}

/// The keyboard's modifier change for `keycode` at `at`, leaving `flags`; the next deadline.
fn change(tap: &Tap, keycode: u16, flags: u64, at: Instant) -> Option<Instant> {
    let raw = Raw::FlagsChanged {
        keycode,
        flags: Flags(flags),
        posted: false,
    };
    tap.dispatch(raw, Some(2), at, || false, || unreachable!());
    tap.deadline.get()
}

/// The deadline at `at`, whose fresh read of the keyboard gives `flags`; the next deadline.
fn sample(tap: &Tap, at: Instant, flags: u64) -> Option<Instant> {
    tap.dispatch(Raw::Deadline, None, at, || false, || Flags(flags));
    tap.deadline.get()
}

/// Left Control and left Command go down at `at`; the hold's deadline.
fn press(tap: &Tap, at: Instant) -> Instant {
    change(tap, 59, 0x1, at);
    change(tap, 55, 0x9, at).expect("the second key starts the chord")
}

/// Left Control's release is lost while left Command stays down. Command's own release then shows
/// both keys up, which proves Control rose but not when, so the hold ends cancelled and nothing
/// it heard is sent: whether the release was lost before the hold's first check, when the
/// microphone opens after the person let go, or after a check had seen the whole chord and
/// within the grace a queued release gets. Mutation: take any cleared flag for a release.
#[test]
fn a_release_that_only_another_keys_event_shows_cancels_the_hold() {
    for confirmed in [false, true] {
        let (tap, ends) = held();
        let due = press(&tap, Instant::now());
        let check = if confirmed {
            sample(&tap, due, 0x9).expect("a hold is checked again")
        } else {
            due
        };
        sample(&tap, check, 0x8).expect("a key read up waits for its release");
        assert!(ends.borrow().is_empty(), "{confirmed}: the hold is on");
        change(&tap, 55, 0, check + Duration::from_millis(10));
        assert_eq!(*ends.borrow(), [true], "{confirmed}");
    }
}

/// A chord key that goes down again while it reads down lost its release too, so its next
/// release can't send what the microphone heard in between. Mutation: ignore a chord key's event
/// that changes no flag.
#[test]
fn a_chord_key_pressed_again_without_its_release_cancels_the_hold() {
    let (tap, ends) = held();
    let due = press(&tap, Instant::now());
    sample(&tap, due, 0x8).expect("a key read up waits for its release");
    change(&tap, 59, 0x9, due + Duration::from_millis(10));
    assert_eq!(*ends.borrow(), [true]);
    change(&tap, 59, 0x8, due + Duration::from_millis(20));
    assert_eq!(*ends.borrow(), [true], "its release ends nothing more");
}

/// A chord key's own release still ends the hold as one: when a check read the key up before its
/// event was heard, and when both keys come up one event after the other. Mutation: reset on a
/// release a check saw first.
#[test]
fn a_chord_keys_own_release_still_releases_the_hold() {
    for queued in [false, true] {
        let (tap, ends) = held();
        let due = press(&tap, Instant::now());
        let check = sample(&tap, due, 0x9).expect("a hold is checked again");
        if queued {
            sample(&tap, check, 0x8).expect("a key read up waits for its release");
        }
        let at = check + Duration::from_millis(10);
        change(&tap, 59, 0x8, at);
        change(&tap, 55, 0, at);
        assert_eq!(*ends.borrow(), [false], "{queued}");
    }
}

#[test]
fn secure_input_hides_a_hold_sample_but_still_resets_a_start_deadline() {
    for checking in [false, true] {
        let events = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&events);
        let tap = Tap::new(
            Box::new(move |event, time| {
                heard.borrow_mut().push((event, time.default_down));
                None
            }),
            Box::new(|_| {}),
            Flags(0x9),
            Box::new(|| true),
            if checking { || true } else { || false },
        );
        tap.dispatch(
            Raw::Deadline,
            None,
            Instant::now(),
            || true,
            || unreachable!(),
        );
        let expected = if checking {
            Event::Deadline
        } else {
            Event::Reset
        };
        assert_eq!(*events.borrow(), [(expected, None)]);
    }
}

/// A key typed with the talk chord's flags: left Control and left Command go down before it.
const TYPED: Raw = Raw::KeyDown {
    keycode: 0,
    repeat: false,
    flags: Flags(0x9),
    posted: false,
};

/// Mutations: tell `lost` before the `Reset`; drop `lose`'s guard; drop `hear`'s guard.
#[test]
fn lost_keys_reset_then_tell_lost_once_and_deliver_nothing_more() {
    let log = Log::default();
    let tap = logged(&log);
    tap.lose(KeysRefused::NotGranted);
    assert_eq!(
        *log.borrow(),
        [Ok(Event::Reset), Err(KeysRefused::NotGranted)]
    );
    tap.lose(KeysRefused::Disabled);
    tap.hear(TYPED, None);
    assert_eq!(
        tap.prev.get(),
        Flags(0),
        "lost keys decode nothing, so nothing sets the timer again"
    );
    drop(MacKeys { tap });
    assert_eq!(log.borrow().len(), 2, "nothing more, not even at the drop");
}

/// Mutation: no `Reset` as the keys drop.
#[test]
fn keys_dropped_while_heard_end_the_gesture() {
    let log = Log::default();
    drop(MacKeys { tap: logged(&log) });
    assert_eq!(*log.borrow(), [Ok(Event::Reset)]);
}

/// The screen watch armed on the tap's thread hears what the tap decodes: a key before the hold's
/// delivery, never a repeat, and lost keys as a change. Mutations: tell the watch after the
/// delivery; hand it a repeat; lose the keys without the `Reset`.
#[test]
fn the_screen_watch_hears_each_key_before_the_hold_and_lost_keys_as_a_change() {
    use crate::input::TalkHeld;
    use crate::platform::screen_watch::rule::{disarm, tests::watch};

    let (bit, wakes) = watch(TalkHeld::default());
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let (delivered, read) = (Rc::clone(&seen), bit.clone());
    let tap = Tap::new(
        Box::new(move |_, _| {
            delivered.borrow_mut().push(read.is_set());
            None
        }),
        Box::new(|_| {}),
        Flags(0x9),
        Box::new(|| true),
        || false,
    );
    let repeat = Raw::KeyDown {
        keycode: 0,
        repeat: true,
        flags: Flags(0x9),
        posted: false,
    };
    tap.hear(repeat, None);
    assert_eq!(
        (bit.is_set(), wakes.len()),
        (false, 0),
        "a repeat is no press"
    );
    tap.hear(TYPED, None);
    assert_eq!(*seen.borrow(), [true], "set before the key is delivered");
    assert_eq!(wakes.len(), 1);

    bit.clear();
    tap.lose(KeysRefused::Disabled);
    assert_eq!(
        (bit.is_set(), wakes.len()),
        (true, 2),
        "lost keys are a change"
    );
    disarm();
}

/// Mutations: answer for a tap that lost its keys, that has no port, whose port is disabled or
/// whose grant reads refused now; act on what is read.
#[test]
fn only_a_live_tap_that_can_hear_now_hears() {
    assert!(!super::hears(), "no tap was made on this thread");
    let hears = |tap: &Rc<Tap>| {
        super::MADE.set(Rc::downgrade(tap));
        super::hears()
    };
    assert!(!hears(&logged(&Log::default())), "a tap with no port");
    let log = Log::default();
    let (refused, asked) = on_port(&log, || false, true, true);
    assert!(!hears(&refused), "a grant revoked with no notice yet");
    let (disabled, _) = on_port(&log, || true, false, true);
    assert!(!hears(&disabled), "a port disabled with no notice yet");
    assert!(
        log.borrow().is_empty() && asked.borrow().is_empty(),
        "a read loses no keys and enables nothing"
    );
    let (tap, _) = on_port(&log, || true, true, true);
    assert_eq!(
        hears(&tap),
        !super::secure_input(),
        "a live tap hears unless secure input hides what is typed"
    );
    tap.lose(KeysRefused::NotGranted);
    assert!(!hears(&tap), "lost keys hear nothing");
    let (tap, _) = on_port(&log, || true, true, true);
    super::MADE.set(Rc::downgrade(&tap));
    drop(tap);
    assert!(!super::hears(), "a dropped tap hears nothing");
}

/// The first delivery loses the keys, once. Mutation: no `gone` check between one event's
/// deliveries.
#[test]
fn keys_lost_by_a_delivery_deliver_nothing_more_of_that_event() {
    let log = Log::default();
    let delivered = Rc::clone(&log);
    let slot: Rc<Cell<Option<Weak<Tap>>>> = Rc::default();
    let losing = Rc::clone(&slot);
    let tap = Tap::new(
        Box::new(move |event, _| {
            delivered.borrow_mut().push(Ok(event));
            if let Some(tap) = losing.take().as_ref().and_then(Weak::upgrade) {
                tap.lose(KeysRefused::NotGranted);
            }
            None
        }),
        Box::new(|_| {}),
        Flags(0),
        Box::new(|| true),
        || false,
    );
    slot.set(Some(Rc::downgrade(&tap)));
    tap.hear(TYPED, None);
    assert_eq!(
        *log.borrow(),
        [
            Ok(Event::Key {
                key: Key::ChordFirst,
                edge: Edge::Down
            }),
            Ok(Event::Reset)
        ],
        "the loss's Reset, then nothing of left Option or the key"
    );
}

/// What a focused attempt told, and when, in order.
type Told = Rc<RefCell<Vec<(shortcut::Event, Instant, Instant)>>>;

/// A focused attempt reading the keys for a window that stays key, telling `told` each event and
/// asking for no deadline after it.
fn focused(told: &Told, deadline: Option<Instant>) -> Scope {
    let (focused, _) = Focused::start(0, || true);
    let heard = Rc::clone(told);
    Scope {
        focused,
        front: Box::new(|| true),
        tell: Box::new(move |event, at| {
            heard.borrow_mut().push((event, at.instant, at.heard_at));
            Wants::Keys(None)
        }),
        wants: Wants::Keys(deadline),
    }
}

#[test]
fn a_queued_release_keeps_both_the_gesture_time_and_the_handler_time() {
    let told = Told::default();
    let mut scope = focused(&told, None);
    let release = shortcut::Event::Key {
        id: PhysicalKey::new(0x61).unwrap(),
        key: shortcut::Key::Function(6),
        edge: Edge::Up,
        held: TalkHeld::default(),
    };
    let seen = Seen {
        front: true,
        secure: false,
        stamp: Some(10_000_000),
        now: 30_000_000,
    };
    let occurred = Instant::now();
    let heard = occurred + Duration::from_millis(20);
    scope.tell(release, seen, heard);
    assert_eq!(*told.borrow(), [(release, occurred, heard)]);
}

/// A claimed plain Esc disarms both deadlines, retires the focused attempt with `Uncertain` and
/// keeps the flags before running its cancellation instead of ordinary delivery; a later
/// ordinary event delivers exactly its own key and the retired attempt hears nothing more.
/// Mutations: run `cancel` first; deliver the `Reset` too; reseed the flags.
#[test]
fn a_claimed_plain_escape_retires_the_deadline_and_scope_without_ordinary_delivery() {
    let log = Log::default();
    let tap = logged(&log);
    let due = Instant::now() + Duration::from_secs(60);
    tap.deadline.set(Some(due));
    tap.prev.set(Flags(0x9));
    let told: Told = Rc::default();
    tap.scope.replace(Some(focused(&told, Some(due))));
    let cancelled: Cell<Option<Instant>> = Cell::new(None);
    let keys = MacKeys {
        tap: Rc::clone(&tap),
    };
    let before = Instant::now();
    keys.on_claimed_plain_escape(|at| {
        assert_eq!(tap.deadline.get(), None, "the live deadline is disarmed");
        assert_eq!(
            tap.scope.borrow().as_ref().and_then(Scope::deadline),
            None,
            "the focused deadline is retired"
        );
        assert_eq!(tap.prev.get(), Flags(0x9), "the flags last seen are kept");
        assert_eq!(
            *told.borrow(),
            [(shortcut::Event::Uncertain, at, at)],
            "the attempt told Uncertain once"
        );
        cancelled.set(Some(at));
    });
    let at = cancelled.get().expect("cancelled once");
    assert!(
        at >= before && at <= Instant::now(),
        "at the time it happened"
    );
    assert_eq!(tap.prev.get(), Flags(0x9), "the flags stay after too");
    assert!(
        log.borrow().is_empty(),
        "a claimed plain Esc is not ordinary delivery"
    );
    tap.hear(TYPED, None);
    assert_eq!(
        *log.borrow(),
        [Ok::<_, KeysRefused>(Event::Key {
            key: Key::Other(PhysicalKey::new(0).expect("0 is a key slot")),
            edge: Edge::Down,
        })],
        "no chord edge from a reseeded flag"
    );
    assert_eq!(told.borrow().len(), 1, "the retired attempt hears no more");
}

/// A claimed plain Esc on lost keys runs its cancellation once and changes nothing: no focused
/// read, no deadline or flag rewrite, no reschedule from the flags last seen. Mutations: read
/// and reschedule anyway; skip `cancel`.
#[test]
fn a_claimed_plain_escape_on_lost_keys_only_cancels() {
    let log = Log::default();
    let tap = logged(&log);
    let due = Instant::now() + Duration::from_secs(60);
    tap.deadline.set(Some(due));
    tap.prev.set(Flags(0x9));
    let told: Told = Rc::default();
    tap.scope.replace(Some(focused(&told, Some(due))));
    tap.gone.set(true);
    let cancelled = Cell::new(0);
    let keys = MacKeys {
        tap: Rc::clone(&tap),
    };
    keys.on_claimed_plain_escape(|_| cancelled.set(cancelled.get() + 1));
    assert_eq!(cancelled.get(), 1, "cancelled once");
    assert_eq!(tap.deadline.get(), Some(due), "the deadline is left alone");
    assert_eq!(tap.prev.get(), Flags(0x9), "the flags are not rewritten");
    assert!(told.borrow().is_empty(), "no focused read");
    assert!(log.borrow().is_empty(), "no ordinary delivery");
}

/// A port that comes back enabled when asked only if `reenables`, and keeps what it was asked.
struct Fake {
    enabled: Cell<bool>,
    reenables: bool,
    asked: Rc<RefCell<Vec<bool>>>,
}

impl Port for Fake {
    fn enable(&self) {
        self.asked.borrow_mut().push(true);
        self.enabled.set(self.reenables);
    }

    fn disable(&self) {
        self.asked.borrow_mut().push(false);
        self.enabled.set(false);
    }

    fn enabled(&self) -> bool {
        self.enabled.get()
    }

    fn invalidate(&self) {}
}

/// The grant as `granted` holds it at each read.
fn grant(granted: &Rc<Cell<bool>>) -> impl Fn() -> bool + 'static {
    let granted = Rc::clone(granted);
    move || granted.get()
}

/// Keys on a port that is `enabled` now and `reenables` when asked, with the grant `granted`
/// reads, logging to `log`; and what the port was asked.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the port's two states, as each test names them"
)]
fn on_port(
    log: &Log,
    granted: impl Fn() -> bool + 'static,
    enabled: bool,
    reenables: bool,
) -> (Rc<Tap>, Rc<RefCell<Vec<bool>>>) {
    let (delivered, lost) = (Rc::clone(log), Rc::clone(log));
    let tap = Tap::new(
        Box::new(move |event, _| {
            delivered.borrow_mut().push(Ok(event));
            None
        }),
        Box::new(move |why| lost.borrow_mut().push(Err(why))),
        Flags(0),
        Box::new(granted),
        || false,
    );
    let asked = Rc::default();
    let port = Fake {
        enabled: Cell::new(enabled),
        reenables,
        asked: Rc::clone(&asked),
    };
    assert!(tap.port.set(Box::new(port)).is_ok());
    (tap, asked)
}

/// A tap the system disabled while the grant holds resets once and is enabled again; one that
/// won't come back is lost as disabled. Mutations: don't re-enable; don't check it came back.
#[test]
fn a_disabled_tap_with_the_grant_resets_once_and_is_enabled_again_or_lost() {
    let granted = Rc::new(Cell::new(true));
    let log = Log::default();
    let (tap, asked) = on_port(&log, grant(&granted), false, true);
    tap.take(Raw::TapDisabled, None);
    assert_eq!(*log.borrow(), [Ok(Event::Reset)]);
    assert_eq!(
        (asked.borrow().clone(), tap.gone.get()),
        (vec![true], false)
    );

    let log = Log::default();
    let (tap, asked) = on_port(&log, grant(&granted), false, false);
    tap.take(Raw::TapDisabled, None);
    assert_eq!(
        *log.borrow(),
        [
            Ok(Event::Reset),
            Ok(Event::Reset),
            Err(KeysRefused::Disabled)
        ]
    );
    assert_eq!(*asked.borrow(), [true]);
}

/// A tap disabled once the grant is gone isn't enabled again: the keys are lost, once, for want
/// of the grant. Mutation: re-enable without reading the grant.
#[test]
fn a_disabled_tap_without_the_grant_is_lost_once_and_never_enabled() {
    let granted = Rc::new(Cell::new(false));
    let log = Log::default();
    let (tap, asked) = on_port(&log, grant(&granted), false, true);
    tap.take(Raw::TapDisabled, None);
    tap.take(Raw::TapDisabled, None);
    assert_eq!(
        *log.borrow(),
        [
            Ok(Event::Reset),
            Ok(Event::Reset),
            Err(KeysRefused::NotGranted)
        ]
    );
    assert!(asked.borrow().is_empty(), "never enabled");
}

/// A tap that won't come back once the grant went away while it was enabled is lost for want of
/// the grant, not as disabled: only granting it again can help. Mutation: blame the tap whatever
/// the grant says now.
#[test]
fn a_tap_that_won_t_come_back_after_a_revoke_is_lost_for_the_grant() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let revoked = move || {
        counted.set(counted.get() + 1);
        counted.get() == 1
    };
    let log = Log::default();
    let (tap, asked) = on_port(&log, revoked, false, false);
    tap.take(Raw::TapDisabled, None);
    assert_eq!(
        *log.borrow(),
        [
            Ok(Event::Reset),
            Ok(Event::Reset),
            Err(KeysRefused::NotGranted)
        ]
    );
    assert_eq!((asked.borrow().clone(), reads.get()), (vec![true], 2));
}

/// At a tick, a grant gone resets and loses the keys; with the grant held, a tap found disabled
/// resets and is enabled again. Mutations: drop the grant check; drop the tap's own check.
#[test]
fn a_tick_loses_keys_without_the_grant_and_re_enables_a_disabled_tap() {
    let granted = Rc::new(Cell::new(false));
    let log = Log::default();
    let (tap, _) = on_port(&log, grant(&granted), true, true);
    tap.fire();
    tap.fire();
    assert_eq!(
        *log.borrow(),
        [Ok(Event::Reset), Err(KeysRefused::NotGranted)]
    );

    granted.set(true);
    let log = Log::default();
    let (tap, asked) = on_port(&log, grant(&granted), false, true);
    tap.fire();
    assert_eq!(*log.borrow(), [Ok(Event::Reset)]);
    assert_eq!(*asked.borrow(), [true]);
    tap.fire();
    assert_eq!(
        log.borrow().len(),
        1,
        "an enabled tap with the grant is left alone"
    );
}

/// Only an unanswered grant lets macOS show its alert: granted, denied and any value IO Kit adds
/// later go to the list. Mutation: read anything but granted as unanswered.
#[test]
fn only_an_unanswered_read_can_show_the_alert() {
    for (access, can) in [
        (0, false),
        (1, false),
        (2, true),
        (3, false),
        (u32::MAX, false),
    ] {
        assert_eq!(unanswered(access), can, "{access}");
    }
}
