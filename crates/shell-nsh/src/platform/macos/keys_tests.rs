//! The Mac's dock keys driven by fake events through the shared hold; no tap, hot key or window is
//! made.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::geometry::ReleasePointer;
use kumochi_protocol::message::{GestureId, ShortcutChord};
use kumochi_shell_core::escape::TalkEscape;
use kumochi_shell_core::input::{Edge, Event, Key};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::delivery::{Deliver, EventTime};
use kumochi_shell_core::platform::macos::keys::{KeysRefused, MacKeys};
use kumochi_shell_core::presence::role::{Capability, Reason, Role};
use kumochi_shell_core::voice::gates::CutView;

use super::{DOCK, Lost, Mac, arm, pull_escape, talk_pressed, watch_with};
use crate::platform::Host;
use crate::platform::keys::{ChordKeys, Hold, Legacy};
use crate::platform::shell::{HoldEnd, HoldKey, KeyEffect, KeysLoss, NativeEvent};
use crate::platform::shortcut::{ACTIVE, tests::Ratchet};

/// Keys whose talk Esc is refused while `refuse` says so, and whose give-back is `trusted`.
struct Fake {
    refuse: Rc<Cell<bool>>,
    trusted: bool,
}

impl ChordKeys for Fake {
    type Talk = ();

    fn take_talk(&self, talk: &mut TalkEscape<()>, _: Option<ShortcutChord>) -> bool {
        let refuse = self.refuse.get();
        talk.acquire(|| if refuse { Err(()) } else { Ok(()) })
            .is_ok()
    }

    fn escape_trusted(&self) -> bool {
        self.trusted
    }

    fn legacy() -> Legacy {
        Legacy::Unwired
    }

    fn pointer() -> Option<ReleasePointer> {
        None
    }

    fn input_stamp() -> u64 {
        1
    }
}

/// A hold on `link` with `fake`'s keys armed, the tap's delivery, and what the pump hears.
fn armed(link: LinkHandle, fake: Fake) -> (Rc<Hold<Fake>>, Deliver, Receiver<NativeEvent>) {
    let (route, told) = async_channel::unbounded();
    let hold = Rc::new(Hold::new(link, route, CutView::default(), || {}));
    let (deliver, _) = arm(&hold, fake, |deliver, _| Ok(deliver)).expect("armed");
    (hold, deliver, told)
}

fn ready() -> LinkHandle {
    LinkHandle::recording().0
}

fn trusted() -> Fake {
    Fake {
        refuse: Rc::default(),
        trusted: true,
    }
}

/// Both chord keys' `edge` at `at`, as the tap delivers them; the last one's deadline.
fn chord(deliver: &Deliver, edge: Edge, at: Instant) -> Option<Instant> {
    let time = EventTime::new(at)
        .with_queued_press(2)
        .with_keyboard_read(Ok);
    [Key::ChordFirst, Key::ChordSecond].map(|key| deliver(Event::Key { key, edge }, time))[1]
}

/// A hold from `at`, recognized at its deadline and released then.
fn hold_and_release(deliver: &Deliver, at: Instant) -> Instant {
    let due = chord(deliver, Edge::Down, at).expect("a deadline");
    deliver(Event::Deadline, EventTime::new(due));
    chord(deliver, Edge::Up, due);
    due
}

fn told(told: &Receiver<NativeEvent>) -> Vec<NativeEvent> {
    std::iter::from_fn(|| told.try_recv().ok()).collect()
}

fn effects(events: &[NativeEvent]) -> Vec<KeyEffect> {
    events
        .iter()
        .filter_map(|event| match event {
            NativeEvent::Keys { effect, .. } => Some(*effect),
            _ => None,
        })
        .collect()
}

/// Mutation: drop the adapter's open send.
#[test]
fn a_double_tap_tells_open_input_once() {
    let (_hold, deliver, heard) = armed(ready(), trusted());
    let at = Instant::now();
    for at in [at, at + Duration::from_millis(100)] {
        chord(&deliver, Edge::Down, at);
        chord(&deliver, Edge::Up, at);
    }
    assert_eq!(effects(&told(&heard)), [KeyEffect::OpenInput]);
}

/// A hold whose talk Esc is refused tells nothing and retires its generation at once, so a newer
/// gesture arms while it is still held. Mutation: keep a refused hold's generation.
#[test]
fn a_hold_with_a_refused_talk_escape_retires_its_generation() {
    let fake = Fake {
        refuse: Rc::new(Cell::new(true)),
        trusted: true,
    };
    let link = ready();
    let gate = link.microphone_gate();
    let (_hold, deliver, heard) = armed(link, fake);
    let due = chord(&deliver, Edge::Down, Instant::now()).expect("a deadline");
    deliver(Event::Deadline, EventTime::new(due));
    assert_eq!(gate.latest(), 1, "hold 1 armed");
    assert_eq!(
        gate.arm(GestureId(2))
            .map(|generation| generation.gesture()),
        Ok(GestureId(2)),
        "hold 1's gate was retired while it is held"
    );
    chord(&deliver, Edge::Up, due);
    assert_eq!(effects(&told(&heard)), [KeyEffect::Ended(GestureId(1))]);
}

/// A refusal tells the pump `KeysLost`, saying a grant would help only without Input
/// Monitoring; the hold is lost and nothing is armed. Mutations: keep the hold on a refusal; tell
/// every refusal as not granted.
#[test]
fn a_refusal_tells_keys_lost_with_whether_a_grant_would_help_and_arms_nothing() {
    for (why, loss) in [
        (KeysRefused::NotGranted, KeysLoss::NotGranted),
        (KeysRefused::Tap, KeysLoss::Failed),
        (KeysRefused::Disabled, KeysLoss::Failed),
    ] {
        let (route, heard) = async_channel::unbounded();
        let lost = Rc::new(Cell::new(0));
        let counted = Rc::clone(&lost);
        let hold = Rc::new(Hold::new(ready(), route, CutView::default(), move || {
            counted.set(counted.get() + 1);
        }));
        let armed = arm(&hold, trusted(), |_, _| Err::<(), _>(why));
        assert_eq!(armed, None);
        assert!(
            matches!(told(&heard)[..], [NativeEvent::KeysLost(told)] if told == loss),
            "{why:?}"
        );
        assert_eq!((hold.lost(), lost.get()), (true, 1));
        assert_eq!(hold.next_stamp(), None, "no later keys");
    }
}

/// The Mac's `REPORT` makes the tap once, and a tap refused for want of Input Monitoring tells the
/// pump `KeysLost`; keys a report leaves unwired make nothing and tell nothing. Mutations: arm
/// whatever the report says; leave `Keys` out of `REPORT`.
#[test]
fn the_mac_report_makes_the_tap_once_and_a_refusal_tells_keys_lost() {
    let _ratchet = Ratchet::at(0, 0);
    let made = Rc::new(Cell::new(0));
    let watch = |keys| {
        let made = Rc::clone(&made);
        let (route, heard) = async_channel::unbounded();
        watch_with(ready(), route, CutView::default(), keys, move |_, _, _| {
            made.set(made.get() + 1);
            Err(KeysRefused::NotGranted)
        });
        told(&heard)
    };
    let unwired = Capability::Unavailable(Reason::NoBackend);
    assert!(watch(unwired).is_empty());
    assert_eq!(made.get(), 0);
    assert!(matches!(
        watch(Mac::REPORT.get(Role::Keys))[..],
        [NativeEvent::KeysLost(KeysLoss::NotGranted)]
    ));
    assert_eq!(made.get(), 1);
}

/// A hold's end is continuous when its talk Esc went back for sure, and not when the give-back
/// may have failed. Mutation: drop the trust from the end.
#[test]
fn a_hold_s_end_is_continuous_only_after_a_trusted_give_back() {
    for trusted in [true, false] {
        let fake = Fake {
            refuse: Rc::default(),
            trusted,
        };
        let (_hold, deliver, heard) = armed(ready(), fake);
        hold_and_release(&deliver, Instant::now());
        let ends: Vec<_> = told(&heard)
            .into_iter()
            .filter_map(|event| match event {
                NativeEvent::Hold {
                    key: HoldKey::End { continuous, .. },
                    ..
                } => Some(continuous),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [trusted]);
    }
}

#[test]
fn a_secure_deadline_skips_a_real_hold_check_but_not_the_start_check() {
    let _ratchet = Ratchet::at(0, 0);
    let (route, _heard) = async_channel::unbounded();
    watch_with(
        ready(),
        route,
        CutView::default(),
        Capability::Available,
        |deliver, lost, checking| Ok(MacKeys::portless(deliver, lost, checking)),
    );
    let keys = super::dock_keys().unwrap();
    let hold = super::dock_hold().unwrap();
    let send = |event, at| super::deliver_event(&hold, &super::Chord, 1, event, EventTime::new(at));
    let pair = |edge, at| {
        [Key::ChordFirst, Key::ChordSecond].map(|key| send(Event::Key { key, edge }, at))[1]
    };
    let due = pair(Edge::Down, Instant::now()).unwrap();
    let check = send(Event::Deadline, due).unwrap();
    assert_eq!(
        keys.secure_deadline_for_test(check),
        Some(check + Duration::from_millis(250))
    );
    assert!(hold.current());
    pair(Edge::Up, check);
    let due = pair(Edge::Down, check).unwrap();
    assert_eq!(keys.secure_deadline_for_test(due), None);
    assert!(!hold.current());
}

/// A default hold through the dock's keys with no tap: left Control and left Command go down,
/// each deadline's fresh read gives the next of `reads`, then `last`'s modifier change arrives.
/// Gives each end the pump was told.
fn ended(reads: &[u64], last: (u16, u64)) -> Vec<HoldEnd> {
    let _ratchet = Ratchet::at(0, 0);
    let (route, heard) = async_channel::unbounded();
    watch_with(
        ready(),
        route,
        CutView::default(),
        Capability::Available,
        |deliver, lost, checking| Ok(MacKeys::portless(deliver, lost, checking)),
    );
    let keys = super::dock_keys().unwrap();
    let start = Instant::now();
    keys.hear_for_test(Some(59), 0x1, start);
    let mut due = keys.hear_for_test(Some(55), 0x9, start).unwrap();
    let mut read = start;
    for &flags in reads {
        read = due;
        due = keys.hear_for_test(None, flags, read).unwrap();
    }
    keys.hear_for_test(Some(last.0), last.1, read + Duration::from_millis(10));
    told(&heard)
        .into_iter()
        .filter_map(|event| match event {
            NativeEvent::Hold {
                key: HoldKey::End { reason, .. },
                ..
            } => Some(reason),
            _ => None,
        })
        .collect()
}

/// Left Control's release is lost before the hold's first check, so the microphone opens after
/// the person let go. Left Command's release then shows both keys up: the pump is told a
/// cancelled end, which sends no `KeyUp` and asks for no picture. Mutation: take any cleared
/// flag for a release.
#[test]
fn a_release_lost_before_the_first_check_cancels_the_hold() {
    assert_eq!(ended(&[0x8], (55, 0)), [HoldEnd::Cancelled]);
}

/// The same loss after a check saw the whole chord, with Command released inside the grace a
/// queued release gets. Mutation: let the other key's event stand in for the missing release.
#[test]
fn a_release_lost_after_a_whole_check_cancels_the_hold() {
    assert_eq!(ended(&[0x9, 0x8], (55, 0)), [HoldEnd::Cancelled]);
}

/// Control's own release, heard after a check already read it up, still sends. Mutation: cancel
/// whenever a check saw a key up first.
#[test]
fn a_release_a_check_read_before_its_event_still_releases() {
    assert_eq!(ended(&[0x9, 0x8], (59, 0x8)), [HoldEnd::Released]);
}

/// A talk Esc press ends the tracked hold through the keys, and a loss meanwhile drops them.
/// Mutations: an empty `talk_pressed`; an empty `drop_keys`.
#[test]
fn a_talk_escape_press_ends_the_hold_and_a_loss_drops_the_keys() {
    let _ratchet = Ratchet::at(0, 0);
    let link = ready();
    let (route, heard) = async_channel::unbounded();
    watch_with(
        link.clone(),
        route,
        CutView::default(),
        Capability::Available,
        |deliver, lost, checking| Ok(MacKeys::portless(deliver, lost, checking)),
    );
    let dock = || {
        DOCK.with(|cell| {
            cell.get()
                .map(|dock| (dock.keys.borrow().is_some(), dock.hold.lost()))
        })
    };
    link.track_input(GestureId(1));
    talk_pressed();
    assert!(matches!(
        told(&heard)[..],
        [NativeEvent::Hold {
            key: HoldKey::End {
                gesture: GestureId(1),
                reason: HoldEnd::Cancelled,
                ..
            },
            ..
        }]
    ));
    assert_eq!(dock(), Some((true, false)));
    link.track_input(GestureId(2));
    heard.close();
    talk_pressed();
    assert_eq!(
        dock(),
        Some((false, true)),
        "the lost hold dropped the keys"
    );
}

/// A claimed Esc fences a hold's tracked tail through the hold's own pull path, retires the
/// shortcut lease and tells no plain Esc of its own. Mutation: send the ordinary plain Esc.
#[test]
fn a_claimed_escape_fences_the_tracked_tail_without_a_plain_escape() {
    let _ratchet = Ratchet::at(0, 41);
    let link = ready();
    let (route, heard) = async_channel::unbounded();
    watch_with(
        link.clone(),
        route,
        CutView::default(),
        Capability::Available,
        |deliver, lost, checking| Ok(MacKeys::portless(deliver, lost, checking)),
    );
    link.track_input(GestureId(1));
    pull_escape();
    assert_eq!(ACTIVE.load(Ordering::SeqCst), 0, "the lease is retired");
    assert!(!link.input_is(GestureId(1)), "the tracked tail is revoked");
    let told = told(&heard);
    assert!(
        matches!(
            told[..],
            [NativeEvent::Hold {
                key: HoldKey::End {
                    gesture: GestureId(1),
                    reason: HoldEnd::Cancelled,
                    continuous: false,
                    pointer: None,
                    ..
                },
                ..
            }]
        ),
        "one cancelled end and no plain Esc"
    );
}

/// With no armed tap, a claimed Esc is safe and still fences the hold it can see, and tells the
/// router nothing: the tap is unwired, not ungranted, and plain Carbon Esc is independent of it.
#[test]
fn a_claimed_escape_without_an_armed_tap_still_fences_the_hold() {
    let _ratchet = Ratchet::at(0, 41);
    let link = ready();
    let (route, heard) = async_channel::unbounded();
    watch_with(
        link.clone(),
        route,
        CutView::default(),
        Capability::Unavailable(Reason::NoBackend),
        |_, _, _| unreachable!("no tap is made"),
    );
    link.track_input(GestureId(1));
    pull_escape();
    assert_eq!(ACTIVE.load(Ordering::SeqCst), 41, "no shortcut was told");
    assert!(!link.input_is(GestureId(1)), "the tracked tail is revoked");
    assert!(matches!(told(&heard)[..], [NativeEvent::Hold { .. }]));
}

/// A loss the keys tell later, as a revoke at a tick does, reaches the pump as `KeysLost`, loses
/// the hold and drops the keys. Mutation: an empty `lost` in `arm`.
#[test]
fn a_later_loss_tells_keys_lost_and_drops_the_keys() {
    let _ratchet = Ratchet::at(0, 0);
    let (route, heard) = async_channel::unbounded();
    let later: Rc<RefCell<Option<Lost>>> = Rc::default();
    let kept = Rc::clone(&later);
    watch_with(
        ready(),
        route,
        CutView::default(),
        Capability::Available,
        move |deliver, lost, checking| {
            kept.replace(Some(lost));
            Ok(MacKeys::portless(deliver, Box::new(|_| {}), checking))
        },
    );
    let dock = || {
        DOCK.with(|cell| {
            cell.get()
                .map(|dock| (dock.keys.borrow().is_some(), dock.hold.lost()))
        })
    };
    assert_eq!(dock(), Some((true, false)));
    assert!(told(&heard).is_empty());
    let lost = later.take().expect("the keys kept their loss");
    lost(KeysRefused::NotGranted);
    assert!(matches!(
        told(&heard)[..],
        [NativeEvent::KeysLost(KeysLoss::NotGranted)]
    ));
    assert_eq!(
        dock(),
        Some((false, true)),
        "the lost hold dropped the keys"
    );
}
