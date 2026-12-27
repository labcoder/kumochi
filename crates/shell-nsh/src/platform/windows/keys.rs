//! The dock's keys on the UI thread: core's keyboard dispatcher on the dock's proxy and the shared
//! [`Hold`] it feeds, whose talk Esc is Ctrl+Alt+Esc for the default chord's holds alone. Plain Esc
//! is one registration on the proxy, held while a drawing is shown or the dock's drag is held, so
//! neither refuses the other; its press normally goes to the pump's Esc, and the drawing's refusal
//! goes to the pump too, which offers Esc's control on the peek instead. A drawing gives the
//! registration back while a Kumochi window is in front ([`foreground`]), so that window's own Esc,
//! an editor's composition or a shortcut capture sees the key. A lost hold gives plain Esc back too.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::ReleasePointer;
use kumochi_protocol::message::{GestureId, ShortcutChord};
use kumochi_shell_core::escape::{self, Front, TalkEscape};
use kumochi_shell_core::input::{Event, TalkHeld, shortcut as custom};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::delivery::EventTime;
#[cfg(not(test))]
use kumochi_shell_core::platform::keys::dispatch::default_down;
use kumochi_shell_core::platform::keys::dispatch::{self, EscapeHotkey, Keys, KeysError};
use kumochi_shell_core::platform::presence::{focus, performance_counter};
use kumochi_shell_core::voice::gates::CutView;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::{binding, shortcut};
use crate::platform::keys::{ChordKeys, Hold, Legacy};
use crate::platform::listener::Continuity;
use crate::platform::shell::{EscapeAsk, KeyEffect, KeysLoss, NativeEvent};

/// Posted to the dock's proxy for the rebuild a current hold made wait; after the tray's
/// `WM_APP + 1` and the dispatcher's `WM_APP + 2`.
const REBUILD: u32 = WM_APP + 3;

/// The dispatcher a delivery comes from: the proxy it's armed on, and its keys.
struct Chord {
    proxy: HWND,
    keys: Weak<Keys>,
}

impl ChordKeys for Chord {
    type Talk = EscapeHotkey;

    fn take_talk(
        &self,
        talk: &mut TalkEscape<EscapeHotkey>,
        custom: Option<ShortcutChord>,
    ) -> bool {
        self.keys.upgrade().is_some_and(|keys| {
            let register = || match custom {
                Some(chord) => EscapeHotkey::register_with_chord(self.proxy, &keys, chord),
                None => EscapeHotkey::register_with_talk_keys(self.proxy, &keys),
            };
            talk.acquire(register).is_ok()
        })
    }

    fn escape_trusted(&self) -> bool {
        self.keys
            .upgrade()
            .is_some_and(|keys| keys.escape_trusted())
    }

    fn legacy() -> Legacy {
        shortcut::legacy()
    }

    fn cancelled_check(&self, sample: Option<[bool; 2]>) -> Option<[bool; 2]> {
        let keys = self.keys.upgrade()?;
        let down = sample.unwrap_or_else(default_down);
        keys.lost_release(down);
        Some(down)
    }

    fn pointer() -> Option<ReleasePointer> {
        pointer()
    }

    fn input_stamp() -> u64 {
        u64::try_from(performance_counter()).unwrap_or_default()
    }
}

/// The dock keys' hold and what Windows keeps beside it: plain Esc, which the newest keys hold
/// for the pump's drawing, and the rebuild a hold made wait.
struct DockHold {
    hold: Hold<Chord>,
    /// The pump's last ask, which the newest keys follow.
    drawing: Cell<EscapeAsk>,
    /// Which window is in front, which the newest keys follow.
    front: Cell<Front>,
    /// The newest keys' plain Esc.
    escape: RefCell<Weak<EscapeLease>>,
    /// The newest keys' dispatcher.
    keys: RefCell<Weak<Keys>>,
    /// A rebuild of the dock waits for the current hold to be done.
    rebuild_owed: Cell<bool>,
}

thread_local! {
    static HOLD: OnceCell<Rc<DockHold>> = const { OnceCell::new() };
}

/// Keeps the link and the route to the pump; the root's one call is queued before its bind.
pub(super) fn watch(link: LinkHandle, route: Sender<NativeEvent>, cuts: CutView) {
    let hold = DockHold {
        // A lost hold no longer hears the pump's drawing, so it gives plain Esc back.
        hold: Hold::new(link, route, cuts, || {
            HOLD.with(|cell| {
                if let Some(hold) = cell.get() {
                    hold.draw(EscapeAsk::Release);
                }
            });
        }),
        drawing: Cell::new(EscapeAsk::Release),
        front: Cell::new(Front::Other),
        escape: RefCell::default(),
        keys: RefCell::default(),
        rebuild_owed: Cell::new(false),
    };
    HOLD.with(|cell| cell.set(Rc::new(hold))).ok();
}

/// Holds plain Esc while a drawing is shown, or gives it back; the pump's ask, on the UI thread.
pub(super) fn escape(ask: EscapeAsk) {
    HOLD.with(|cell| {
        if let Some(hold) = cell.get() {
            hold.draw(ask);
        }
    });
    super::dock::escape_given_back();
}

/// The window in front changed: while it is a Kumochi window, it takes plain Esc itself, and a shown
/// drawing gives the registration back to it.
pub(super) fn foreground(front: Front) {
    HOLD.with(|cell| {
        if let Some(hold) = cell.get() {
            hold.front.set(front);
            if let Some(escape) = hold.escape.borrow().upgrade() {
                escape.front(front);
            }
        }
    });
    super::dock::escape_given_back();
}

/// Defers the dock's rebuild while a hold is current, since the old keys' disarm would reset it: a
/// hold is engaged, or its input is still tracked. A deferred rebuild is owed, and the first
/// delivery that finds the hold done posts it to the proxy.
pub(super) fn defer_rebuild() -> bool {
    HOLD.with(|cell| {
        cell.get().is_some_and(|hold| {
            let current = hold.hold.current();
            hold.rebuild_owed.set(hold.rebuild_owed.get() || current);
            current
        })
    })
}

/// Which of `held`, the talk keys down at a hold's release, are still down.
pub(super) fn still_down(held: TalkHeld) -> TalkHeld {
    let keys = HOLD.with(|cell| cell.get().and_then(|hold| hold.keys.borrow().upgrade()));
    keys.map_or_default(|keys| keys.still_down(held))
}

/// Gives the talk Esc back if `gesture`'s keys still hold it: the pump's owner refused that hold.
pub(super) fn release_talk(gesture: GestureId) {
    HOLD.with(|cell| {
        if let Some(hold) = cell.get() {
            hold.hold.release_talk(gesture);
        }
    });
}

/// Follows `chord` as the saved custom chord, from the next neutral.
pub(super) fn follow(chord: ShortcutChord) {
    HOLD.with(|cell| {
        if let Some(hold) = cell.get() {
            hold.hold.follow(chord);
        }
    });
}

/// The saved custom chord's `event` from `keys` on `proxy`; returns what it needs next.
pub(super) fn hear(
    proxy: HWND,
    keys: &Weak<Keys>,
    event: custom::Event,
    at: EventTime,
) -> custom::Wants {
    HOLD.with(|cell| {
        cell.get().map_or(custom::Wants::Neutral, |hold| {
            let keys = Weak::clone(keys);
            let wants = hold.hold.hear(&Chord { proxy, keys }, event, at);
            hold.post_rebuild(proxy);
            wants
        })
    })
}

/// The dock keys' one plain Esc on the armed proxy, shared by a shown drawing and a held drag.
pub(super) type EscapeLease = escape::EscapeLease<HWND, EscapeHotkey, KeysError>;

/// A drag's hold on plain Esc, given back as it drops.
pub(super) type DragEscape = escape::DragEscape<HWND, EscapeHotkey, KeysError>;

/// The lease that registers plain Esc for `keys` and tells `tell` of the drawing's refusal.
pub(super) fn escape_lease(keys: &Rc<Keys>, tell: impl Fn(bool) + 'static) -> Rc<EscapeLease> {
    let keys = Rc::clone(keys);
    EscapeLease::new(move |proxy| EscapeHotkey::register(proxy, &keys), tell)
}

/// Where the pointer is as the keys see an event; none when it can't be read.
#[cfg(not(test))]
fn pointer() -> Option<ReleasePointer> {
    <super::Windows as crate::platform::Watch>::cursor().map(ReleasePointer)
}

/// The tests' pointer, fixed: a locked or secure desktop refuses the real one.
#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the real pointer can be unreadable"
)]
fn pointer() -> Option<ReleasePointer> {
    Some(ReleasePointer(tests::POINTER))
}

#[cfg(test)]
fn default_down() -> [bool; 2] {
    [false; 2]
}

impl DockHold {
    /// Delivers `event` to the hold, a plain Esc told on the way, then tells a double tap's open;
    /// returns the gesture's next deadline.
    fn deliver(&self, stamp: u64, chord: &Chord, event: Event, at: EventTime) -> Option<Instant> {
        if let Some(serial) = at.dismiss_escape {
            self.hold.send(NativeEvent::DismissEscape(serial));
            return None;
        }
        // The plain lease fires only with no modifier down, and a hold's own Esc comes as Reset
        // through the talk chord, so every Escape is a press.
        let press =
            || (event == Event::Escape).then_some(KeyEffect::Escape(at.speech_escape_owner));
        let delivered = self.hold.deliver(stamp, chord, event, at, press);
        if let Some(effect) = delivered.open_input {
            self.hold.send(NativeEvent::Keys { stamp, effect });
        }
        delivered.deadline
    }

    /// Takes the rebuild a hold made wait, once that hold is done.
    fn rebuild_due(&self) -> bool {
        let due = self.rebuild_owed.get() && !self.hold.current();
        if due {
            self.rebuild_owed.set(false);
        }
        due
    }

    /// Posts the owed rebuild to `proxy`, since the delivery runs inside the dispatcher the rebuild
    /// disarms; a post Windows refuses stays owed.
    // shortcut: a hold whose tracked input clears with no later key delivery, or never clears, keeps the old keys until the next delivery, ask, front change or drag end; have the pump's clear and revoke ask for the recheck if that shows.
    #[expect(
        unsafe_code,
        reason = "posts the waited rebuild to the dock's own proxy"
    )]
    fn post_rebuild(&self, proxy: HWND) {
        if self.rebuild_due() {
            // SAFETY: a message with no pointers, posted to the dock's live proxy.
            let posted = unsafe { PostMessageW(Some(proxy), REBUILD, WPARAM(0), LPARAM(0)) };
            self.rebuild_owed.set(posted.is_err());
        }
    }

    /// Follows the pump's drawing, which a lost hold no longer hears.
    fn draw(&self, ask: EscapeAsk) {
        let ask = if self.hold.lost() {
            EscapeAsk::Release
        } else {
            ask
        };
        self.drawing.set(ask);
        if let Some(escape) = self.escape.borrow().upgrade() {
            escape.draw(ask);
        }
    }
}

/// The dock's keys: core's dispatcher, made before the dock's proxy, whose messages it reads
/// first, and armed on that proxy once it is made.
pub(super) struct KeysUi {
    pub(super) keys: Rc<Keys>,
    pub(super) escape: Rc<EscapeLease>,
    hold: Rc<DockHold>,
    /// Counts the `KeysUi` made on this thread; told with every effect, so the pump drops an
    /// earlier one's.
    stamp: u64,
    armed: Cell<bool>,
}

impl KeysUi {
    /// `None` until the root has handed over the link and the route, and for good once the
    /// hold is lost, so no later dock arms anything.
    pub(super) fn new() -> Option<Self> {
        let hold = HOLD.with(|cell| cell.get().cloned())?;
        let stamp = hold.hold.next_stamp()?;
        let keys = Rc::new(
            Keys::new(panel_owns_escape, None)
                .with_dismiss_escape(crate::platform::dismiss_escape_owner),
        );
        let told = Rc::clone(&hold);
        let escape = escape_lease(&keys, move |refused| {
            let effect = KeyEffect::EscapeRefused(refused);
            told.hold.send(NativeEvent::Keys { stamp, effect });
        });
        escape.draw(hold.drawing.get());
        escape.front(hold.front.get());
        hold.escape.replace(Rc::downgrade(&escape));
        hold.keys.replace(Rc::downgrade(&keys));
        Some(Self {
            keys,
            escape,
            hold,
            stamp,
            armed: Cell::new(false),
        })
    }

    /// Answers the proxy's key messages: `true` when one is consumed.
    pub(super) fn on_message(
        &self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> bool {
        if message == REBUILD {
            if !super::dock::rebuild() {
                self.hold.rebuild_owed.set(true);
            }
            return true;
        }
        self.observe_message(|| self.keys.on_message(hwnd, message, wparam, lparam))
    }

    fn observe_message<T>(&self, dispatch: impl FnOnce() -> T) -> T {
        let before = self.keys.shortcut_epoch();
        let result = dispatch();
        let continuity = if self.keys.shortcut_epoch() == before {
            Continuity::Kept
        } else {
            Continuity::Broke
        };
        shortcut::heard(continuity, &self.keys);
        result
    }

    /// Arms Raw Input on `proxy`, the dock's live proxy; a refusal fails the role for good.
    pub(super) fn arm(&self, proxy: HWND) {
        let (hold, stamp) = (Rc::clone(&self.hold), self.stamp);
        let chord = self.chord(proxy);
        let deliver = move |event: Event, at: EventTime| {
            let next = hold.deliver(stamp, &chord, event, at);
            hold.post_rebuild(proxy);
            next
        };
        if dispatch::arm(proxy, &self.keys, Box::new(deliver)).is_ok() {
            self.armed.set(true);
            shortcut::armed(&self.keys, proxy);
            self.escape.arm(proxy);
        } else {
            self.hold.hold.send(NativeEvent::KeysLost(KeysLoss::Failed));
            self.hold.hold.lose();
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.hold.hold.stopping()
    }

    /// Fence even a released hold's tracked input, without sending a second plain Esc to the pump.
    pub(super) fn pull_escape(&self, proxy: HWND) {
        self.observe_message(|| {
            self.keys.on_claimed_plain_escape(proxy, |at| {
                self.hold
                    .hold
                    .pull_escape(self.stamp, &self.chord(proxy), at);
                self.hold.post_rebuild(proxy);
            });
        });
    }

    /// Ends the hold and gives its Esc back, then stops what `arm` started: while `proxy`, the
    /// window it armed, lives.
    pub(super) fn disarm(&self, proxy: HWND) {
        let reset = EventTime::new(Instant::now());
        self.hold
            .deliver(self.stamp, &self.chord(proxy), Event::Reset, reset);
        self.escape.disarm();
        if self.armed.get() {
            shortcut::disarm();
            dispatch::disarm(proxy, &self.keys);
        }
    }

    fn chord(&self, proxy: HWND) -> Chord {
        let keys = Rc::downgrade(&self.keys);
        Chord { proxy, keys }
    }
}

/// A plain Esc is the typing panel's while it is in front, and nobody's otherwise.
fn panel_owns_escape() -> bool {
    binding::panel().is_some_and(|panel| panel == focus::foreground())
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use async_channel::Receiver;
    use kumochi_protocol::geometry::PhysicalPoint;
    use kumochi_protocol::message::GestureId;
    use kumochi_shell_core::escape::SpeechEscapeOwner;
    use kumochi_shell_core::input::{Edge, Key, PhysicalKey};
    use kumochi_shell_core::platform::microphone::MicError;
    use windows::Win32::UI::WindowsAndMessaging::WM_INPUTLANGCHANGE;

    use super::super::binding::tests::{Window, panel_under};
    use super::*;
    use crate::platform::shell::KeyEffect::{Ended, Escape, EscapeRefused, OpenInput, Recognized};
    use crate::platform::shell::{HoldEnd, HoldKey};
    use crate::platform::shortcut::tests::Ratchet;

    /// Where the keys see the pointer in tests.
    pub(super) const POINTER: PhysicalPoint = PhysicalPoint([640, 360]);

    /// Far past any hold's deadline.
    const LATER: Duration = Duration::from_secs(5);

    /// This thread's hold on `link`, and what the pump hears from it.
    pub(in crate::platform::windows) fn wired(link: LinkHandle) -> Receiver<NativeEvent> {
        let (route, told) = async_channel::unbounded();
        watch(link, route, CutView::default());
        told
    }

    /// A link whose voice was ready before any key here.
    pub(in crate::platform::windows) fn ready() -> LinkHandle {
        LinkHandle::recording().0
    }

    /// What the pump heard of the keys' role, each with its stamp. Each recognized hold's generation
    /// is retired, as the pump's owner would.
    pub(in crate::platform::windows) fn heard(
        told: &Receiver<NativeEvent>,
    ) -> Vec<(u64, KeyEffect)> {
        std::iter::from_fn(|| told.try_recv().ok())
            .filter_map(|event| match event {
                NativeEvent::Keys { stamp, effect } => Some((stamp, effect)),
                NativeEvent::Hold {
                    key:
                        HoldKey::Recognized {
                            generation: Ok(generation),
                            ..
                        },
                    ..
                } => {
                    generation.discard_unstarted().ok();
                    None
                }
                NativeEvent::Hold { .. } => None,
                other => panic!("not a key effect: {other:?}"),
            })
            .collect()
    }

    /// The hotkey id `keys` hold plain Esc under, if any.
    pub(in crate::platform::windows) fn plain_id(keys: &Keys) -> Option<usize> {
        keys.held_plain_escape()
            .and_then(|id| usize::try_from(id).ok())
    }

    /// The armed dispatcher's step after each delivery.
    pub(in crate::platform::windows) fn delivered(keys: &KeysUi, proxy: HWND) {
        keys.hold.post_rebuild(proxy);
    }

    pub(in crate::platform::windows) const REBUILT: u32 = super::REBUILD;

    pub(in crate::platform::windows) fn talk_held() -> bool {
        HOLD.with(|cell| cell.get().is_some_and(|hold| hold.hold.talk_held()))
    }

    impl KeysUi {
        /// `event` as the armed dispatcher delivers it, for no window, so no Esc is registered.
        pub(in crate::platform::windows) fn deliver(
            &self,
            event: Event,
            at: Instant,
        ) -> Option<Instant> {
            self.deliver_queued(event, at, 2)
        }

        /// As `deliver`, with a chord key's make queued at keyboard tick `queued`.
        fn deliver_queued(&self, event: Event, at: Instant, queued: u64) -> Option<Instant> {
            // As `WM_INPUT` reads it: the chord can be read back after a reset.
            let at = EventTime::new(at)
                .with_queued_press(queued)
                .with_keyboard_read(Ok);
            self.hold
                .deliver(self.stamp, &self.chord(HWND::default()), event, at)
        }
    }

    fn key(key: Key, edge: Edge) -> Event {
        Event::Key { key, edge }
    }

    /// Left Ctrl and left Alt pressed at `from`, after the link's voice was ready, and held to
    /// their deadline, which this returns.
    pub(in crate::platform::windows) fn hold(keys: &KeysUi, from: Instant) -> Instant {
        hold_queued(keys, from, 2)
    }

    /// As `hold`, with both makes queued at keyboard tick `queued`.
    fn hold_queued(keys: &KeysUi, from: Instant, queued: u64) -> Instant {
        keys.deliver_queued(key(Key::ChordFirst, Edge::Down), from, queued);
        let due = keys.deliver_queued(key(Key::ChordSecond, Edge::Down), from, queued);
        let due = due.expect("a hold's deadline");
        keys.deliver(Event::Deadline, due);
        due
    }

    /// Both chord keys down and up at `at`, inside the hold's threshold.
    pub(in crate::platform::windows) fn tap(keys: &KeysUi, at: Instant) {
        for edge in [Edge::Down, Edge::Up] {
            for held in [Key::ChordFirst, Key::ChordSecond] {
                keys.deliver(key(held, edge), at);
            }
        }
    }

    pub(in crate::platform::windows) fn release(keys: &KeysUi, at: Instant) {
        keys.deliver(key(Key::ChordFirst, Edge::Up), at);
        keys.deliver(key(Key::ChordSecond, Edge::Up), at);
    }

    #[test]
    fn the_first_raw_pair_after_a_lost_release_starts_a_new_hold() {
        next_raw_pair([false; 2]);
    }

    #[test]
    fn the_other_keys_break_before_the_timer_also_forgets_the_lost_release() {
        next_raw_pair([true, false]);
    }

    fn next_raw_pair(down: [bool; 2]) {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
        use windows::Win32::UI::Input::RAWKEYBOARD;
        use windows::Win32::UI::WindowsAndMessaging::RI_KEY_BREAK;

        let told = wired(ready());
        let keys = KeysUi::new().unwrap();
        let chord = keys.chord(HWND::default());
        let send = |event, at| keys.hold.deliver(keys.stamp, &chord, event, at);
        let raw = |now, make, flags| {
            let mut at = EventTime::new(now)
                .with_queued_press(2)
                .with_keyboard_read(Ok);
            let raw = RAWKEYBOARD {
                MakeCode: make,
                Flags: flags,
                ..Default::default()
            };
            let (event, _) = keys
                .keys
                .input_for_test((HANDLE::default(), raw), &mut at, Some(HKL::default()))
                .unwrap();
            send(event, at)
        };
        let press = |now| {
            [0x1D, 0x38].map(|make| raw(now, make, 0))[1].expect("the second make starts the chord")
        };
        let sample = |now, down| {
            let mut at = EventTime::new(now);
            at.default_down = Some(down);
            send(Event::Deadline, at)
        };
        let due = press(Instant::now());
        let check = sample(due, [true; 2]).unwrap();
        let last = sample(check, down).unwrap();
        if down[0] {
            assert_eq!(raw(check, 0x1D, u16::try_from(RI_KEY_BREAK).unwrap()), None);
        } else {
            assert_eq!(sample(last, [false; 2]), None);
        }
        assert_eq!(
            heard(&told),
            [(1, Recognized(GestureId(1))), (1, Ended(GestureId(1)))]
        );
        sample(press(last + LATER), [true; 2]);
        assert_eq!(heard(&told), [(1, Recognized(GestureId(2)))]);
    }

    #[test]
    fn a_recognized_hold_takes_the_chord_escape_and_retires_its_generation() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        assert!(talk_held(), "the chord Esc is the hold's");
        release(&keys, due);
        assert!(!talk_held(), "given back with its keys");
        let first = heard(&told);
        let due = hold(&keys, due + LATER);
        release(&keys, due);
        assert_eq!(
            [first, heard(&told)].concat(),
            [
                (1, Recognized(GestureId(1))),
                (1, Ended(GestureId(1))),
                (1, Recognized(GestureId(2))),
                (1, Ended(GestureId(2)))
            ],
            "the owner retired the first hold's gate, so the second arms"
        );
    }

    /// The screen watch asks the newest keys which talk keys are still down. Mutations: answer the
    /// release's as they were; keep no dispatcher to ask.
    #[test]
    fn the_newest_keys_say_which_talk_keys_are_still_down() {
        let _told = wired(ready());
        let [f5, f6] = [0x3F, 0x40].map(PhysicalKey::new);
        let both = TalkHeld([f5, f6, None, None]);
        let old = KeysUi::new().expect("wired");
        old.keys.press_for_tests(0x3F);
        let keys = KeysUi::new().expect("wired");
        keys.keys.press_for_tests(0x40);
        assert_eq!(super::still_down(both), TalkHeld([None, f6, None, None]));
    }

    /// A custom hold's Esc is its own lease, so the default's is still free. Mutation: register the
    /// default's for it.
    #[test]
    fn a_custom_chord_s_escape_is_not_the_default_s() {
        let _told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let mut talk = TalkEscape::default();
        let custom = ShortcutChord::new(4, Some(6)).ok();
        assert!(keys.chord(HWND::default()).take_talk(&mut talk, custom));
        assert!(EscapeHotkey::register_with_talk_keys(HWND::default(), &keys.keys).is_ok());
    }

    /// What the pump heard of each recognized hold's generation, and the keys' effects.
    fn recognitions(
        told: &Receiver<NativeEvent>,
    ) -> (Vec<(GestureId, Option<MicError>)>, Vec<KeyEffect>) {
        let (mut recognized, mut effects) = (Vec::new(), Vec::new());
        for event in std::iter::from_fn(|| told.try_recv().ok()) {
            match event {
                NativeEvent::Hold {
                    key:
                        HoldKey::Recognized {
                            gesture,
                            generation,
                            ..
                        },
                    ..
                } => recognized.push((gesture, generation.err())),
                NativeEvent::Keys { effect, .. } => effects.push(effect),
                _ => {}
            }
        }
        (recognized, effects)
    }

    /// A hold recognized before the owner's turn retires the last one arms when that one was
    /// never claimed: it retired as its keys went up. Mutation: end an unclaimed generation as
    /// RELEASED.
    #[test]
    fn a_hold_recognized_before_the_owner_retires_an_unclaimed_last_one_arms() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        release(&keys, due);
        hold(&keys, due + LATER);
        assert!(talk_held(), "the second hold took the Esc");
        assert_eq!(
            recognitions(&told),
            (
                vec![(GestureId(1), None), (GestureId(2), None)],
                vec![
                    Recognized(GestureId(1)),
                    Ended(GestureId(1)),
                    Recognized(GestureId(2))
                ]
            )
        );
    }

    /// A hold recognized while the last one's microphone still joins arms none: the owner is told
    /// it unarmed, so it can say so, and no Esc, talk hold or key effect is taken for it.
    /// Mutation: send `KeyEffect::Recognized` for an unarmed hold.
    #[test]
    fn a_hold_recognized_while_the_last_one_s_microphone_joins_is_told_unarmed() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        let first = std::iter::from_fn(|| told.try_recv().ok()).find_map(|event| match event {
            NativeEvent::Hold {
                key:
                    HoldKey::Recognized {
                        generation: Ok(generation),
                        ..
                    },
                ..
            } => Some(generation),
            _ => None,
        });
        let _joining = first
            .expect("armed")
            .reserve()
            .expect("its start is claimed");
        release(&keys, due);
        hold(&keys, due + LATER);
        assert!(!talk_held(), "an unarmed hold takes no Esc");
        let talking = HOLD.with(|cell| cell.get().and_then(|hold| hold.hold.talking()));
        assert_eq!(talking, None, "nor the talk hold");
        assert_eq!(
            recognitions(&told),
            (
                vec![(GestureId(2), Some(MicError::Stale))],
                vec![Recognized(GestureId(1)), Ended(GestureId(1))]
            )
        );
    }

    /// The owner's late refusal of an earlier hold leaves the current hold's Esc; its refusal of
    /// the current one gives it back. Mutation: release without the gesture check.
    #[test]
    fn the_owner_gives_back_only_its_own_hold_s_escape() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        release(&keys, due);
        heard(&told);
        hold(&keys, due + LATER);
        assert!(talk_held());
        release_talk(GestureId(1));
        assert!(talk_held(), "the earlier hold's refusal leaves it");
        release_talk(GestureId(2));
        assert!(!talk_held(), "its own refusal gives it back");
    }

    /// A cancel revokes its hold's input before the pump hears it, so no queued PCM of it is
    /// written meanwhile; a release leaves its tail's. Mutation: no revoke at the edge.
    #[test]
    fn a_cancel_revokes_its_hold_s_input_before_the_pump_hears_it() {
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        keys.deliver(Event::Reset, due);
        assert!(!link.input_is(GestureId(1)), "revoked at the edge");
        release(&keys, due);
        heard(&told);
        let due = hold(&keys, due + LATER);
        link.track_input(GestureId(2));
        release(&keys, due);
        assert!(link.input_is(GestureId(2)), "a release keeps its tail");
        assert_eq!(
            heard(&told),
            [(1, Recognized(GestureId(2))), (1, Ended(GestureId(2)))]
        );
    }

    /// `event` after hold 1's release and hold 2's recognition, which armed hold 2's generation
    /// before the pump tracked it, revokes hold 1's tracked tail and tells the pump hold 1 ended
    /// cancelled.
    fn cancel_revokes_a_released_hold_s_tracked_tail(event: Event) {
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        release(&keys, due);
        heard(&told);
        let later = hold(&keys, due + LATER);
        assert_eq!(link.microphone_gate().latest(), 2, "hold 2 armed");
        keys.deliver(event, later);
        assert!(!link.input_is(GestureId(1)), "its tail was revoked");
        let ended = std::iter::from_fn(|| told.try_recv().ok()).filter_map(|told| match told {
            NativeEvent::Hold {
                key:
                    HoldKey::End {
                        gesture,
                        reason: HoldEnd::Cancelled,
                        ..
                    },
                ..
            } => Some(gesture),
            _ => None,
        });
        assert_eq!(ended.collect::<Vec<_>>(), [GestureId(1), GestureId(2)]);
    }

    /// Mutations: revoke only the reset's own end's input; revoke by generation.
    #[test]
    fn a_reset_revokes_a_released_hold_s_tracked_tail_and_tells_the_pump() {
        cancel_revokes_a_released_hold_s_tracked_tail(Event::Reset);
    }

    /// The keys read the pointer at a recognition and at each end they deliver; an end only the
    /// fence sees has none. Mutation: pass none at a delivered end.
    #[test]
    fn a_hold_carries_the_pointer_where_its_keys_saw_it_and_a_fenced_end_none() {
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        release(&keys, due);
        let later = hold(&keys, due + LATER);
        keys.deliver(Event::Reset, later);
        let at = Some(ReleasePointer(POINTER));
        let pointers = std::iter::from_fn(|| told.try_recv().ok()).filter_map(|told| match told {
            NativeEvent::Hold {
                key:
                    HoldKey::Recognized {
                        gesture,
                        generation,
                        pointer,
                        ..
                    },
                ..
            } => {
                generation
                    .map(|generation| generation.discard_unstarted().ok())
                    .ok();
                Some(("recognized", gesture, pointer))
            }
            NativeEvent::Hold {
                key: HoldKey::End {
                    gesture, pointer, ..
                },
                ..
            } => Some(("end", gesture, pointer)),
            _ => None,
        });
        assert_eq!(
            pointers.collect::<Vec<_>>(),
            [
                ("recognized", GestureId(1), at),
                ("end", GestureId(1), at),
                ("recognized", GestureId(2), at),
                ("end", GestureId(1), None),
                ("end", GestureId(2), at),
            ]
        );
    }

    /// Mutation: fence only a reset, not an Esc.
    #[test]
    fn an_escape_revokes_a_released_hold_s_tracked_tail_and_tells_the_pump() {
        cancel_revokes_a_released_hold_s_tracked_tail(Event::Escape);
    }

    #[test]
    fn a_pull_escape_ends_a_live_chord_even_when_the_older_tail_is_tracked() {
        let _ratchet = Ratchet::at(0, 0);
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        release(&keys, due);
        heard(&told);
        hold(&keys, due + LATER);
        assert!(talk_held());
        keys.pull_escape(HWND::default());
        assert!(!link.input_is(GestureId(1)));
        assert!(!talk_held());
        assert_eq!(
            heard(&told),
            [(1, Recognized(GestureId(2))), (1, Ended(GestureId(2)))]
        );
    }

    /// The route lost as hold 2's recognition is sent, after hold 1's release: hold 1's tracked
    /// tail is revoked and hold 2's armed generation retires, so a later hold arms. Mutations:
    /// revoke by generation on loss; drop the loss's `cancel_current`.
    #[test]
    fn a_route_lost_at_a_newer_recognition_revokes_the_tracked_tail_and_retires_its_generation() {
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        release(&keys, due);
        heard(&told);
        let later = due + LATER;
        keys.deliver(key(Key::ChordFirst, Edge::Down), later);
        let due = keys.deliver(key(Key::ChordSecond, Edge::Down), later);
        assert!(told.close());
        keys.deliver(Event::Deadline, due.expect("hold 2's deadline"));
        assert_eq!(link.microphone_gate().latest(), 2, "hold 2 armed");
        assert!(!link.input_is(GestureId(1)), "its tail was revoked");
        assert!(
            link.microphone_gate().arm(GestureId(3)).is_ok(),
            "hold 2's generation retired"
        );
    }

    /// The route lost after hold 1's release revokes its tail, though its keys are up. Mutation:
    /// revoke only the hold that still has the talk Esc.
    #[test]
    fn a_lost_route_revokes_a_released_hold_s_tail() {
        let link = ready();
        let told = wired(link.clone());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        link.track_input(GestureId(1));
        release(&keys, due);
        heard(&told);
        assert!(told.close());
        for held in [Key::ChordFirst, Key::ChordSecond] {
            keys.deliver(key(held, Edge::Down), due + LATER);
        }
        assert!(!link.input_is(GestureId(1)), "its tail was revoked");
    }

    #[test]
    fn a_refused_chord_escape_is_never_told_and_collects_nothing() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        keys.keys.refuse_talk_escape.set(true);
        let due = hold(&keys, Instant::now());
        assert!(!talk_held());
        release(&keys, due);
        keys.keys.refuse_talk_escape.set(false);
        hold(&keys, due + LATER);
        assert_eq!(
            heard(&told),
            [(1, Ended(GestureId(1))), (1, Recognized(GestureId(2)))],
            "its gate was retired, so the next hold arms"
        );
    }

    /// A hold on `link` with its makes queued at `queued`: nothing is heard, its gate never arms
    /// and it takes no Esc.
    fn refused(link: LinkHandle, queued: u64) {
        let gate = link.microphone_gate();
        let told = wired(link);
        let keys = KeysUi::new().expect("wired");
        let due = hold_queued(&keys, Instant::now(), queued);
        assert!(!talk_held());
        release(&keys, due);
        assert_eq!(heard(&told).len(), 0);
        assert_eq!(gate.latest(), 0, "never armed");
    }

    #[test]
    fn a_hold_on_a_link_not_ready_arms_nothing() {
        refused(LinkHandle::detached(), 2);
    }

    #[test]
    fn a_hold_pressed_at_the_readiness_tick_arms_nothing() {
        // `ready()` was ready at tick 1: a make queued then may have come before it.
        refused(ready(), 1);
    }

    #[test]
    fn a_hold_on_a_quitting_link_arms_nothing() {
        let link = ready();
        assert!(link.begin_quit());
        refused(link, 2);
    }

    #[test]
    fn a_double_tap_is_told_once_and_nothing_once_the_route_is_lost() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let at = Instant::now();
        tap(&keys, at);
        tap(&keys, at + Duration::from_millis(100));
        assert_eq!(heard(&told), [(1, OpenInput)]);
        assert!(told.close());
        tap(&keys, at + LATER);
        tap(&keys, at + LATER + Duration::from_millis(100));
        assert_eq!(heard(&told).len(), 0);
        let down = key(Key::ChordFirst, Edge::Down);
        keys.deliver(down, at + LATER * 2);
        let alt = key(Key::ChordSecond, Edge::Down);
        assert_eq!(
            keys.deliver(alt, at + LATER * 2),
            None,
            "the lost send lost the hold"
        );
    }

    #[test]
    fn a_lost_route_gives_the_escape_back_and_delivers_nothing_more() {
        let link = ready();
        let gate = link.microphone_gate();
        drop(wired(link));
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        assert!(!talk_held(), "given back as the route failed");
        release(&keys, due);
        let later = due + LATER;
        for event in [Key::ChordFirst, Key::ChordSecond].map(|held| key(held, Edge::Down)) {
            assert_eq!(keys.deliver(event, later), None, "nothing more");
        }
        keys.deliver(Event::Deadline, later + LATER);
        assert_eq!(
            gate.latest(),
            0,
            "the key-down's failed send lost it before it armed"
        );
        assert!(!talk_held());
        assert!(KeysUi::new().is_none(), "no later dock gets keys to arm");
        assert!(gate.arm(GestureId(2)).is_ok(), "nothing holds the gate");
    }

    #[test]
    fn an_uncertain_escape_release_refuses_every_later_hold() {
        let _ratchet = Ratchet::at(0, 0);
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        let window = Window::top_level();
        // Registered for no window, so giving it back to a real one fails: uncertain.
        assert!(!keys.on_message(window.0, WM_INPUTLANGCHANGE, WPARAM(0), LPARAM(0)));
        keys.deliver(Event::Reset, due);
        release(&keys, due);
        let due = hold(&keys, due + LATER);
        release(&keys, due);
        assert_eq!(
            heard(&told),
            [
                (1, Recognized(GestureId(1))),
                (1, Ended(GestureId(1))),
                (1, Ended(GestureId(2)))
            ]
        );
    }

    /// An end whose talk Esc went back is continuous; one whose Esc couldn't go back isn't.
    /// Mutation: drop the Esc trust from the end.
    #[test]
    fn an_end_whose_escape_couldn_t_go_back_is_not_continuous() {
        let _ratchet = Ratchet::at(0, 0);
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let due = hold(&keys, Instant::now());
        release(&keys, due);
        let due = hold(&keys, due + LATER);
        let window = Window::top_level();
        // Registered for no window, so giving it back to a real one fails: uncertain.
        assert!(!keys.on_message(window.0, WM_INPUTLANGCHANGE, WPARAM(0), LPARAM(0)));
        release(&keys, due);
        let ends = std::iter::from_fn(|| told.try_recv().ok()).filter_map(|told| match told {
            NativeEvent::Hold {
                key: HoldKey::Recognized { generation, .. },
                ..
            } => {
                generation
                    .map(|generation| generation.discard_unstarted().ok())
                    .ok();
                None
            }
            NativeEvent::Hold {
                key:
                    HoldKey::End {
                        gesture,
                        continuous,
                        ..
                    },
                ..
            } => Some((gesture, continuous)),
            _ => None,
        });
        assert_eq!(
            ends.collect::<Vec<_>>(),
            [(GestureId(1), true), (GestureId(2), false)]
        );
    }

    #[test]
    fn plain_escape_is_held_while_a_drawing_or_a_drag_holds_it() {
        let keys = Rc::new(Keys::new(|| false, None));
        let escape = escape_lease(&keys, |_| {});
        let held = || plain_id(&keys).is_some();
        escape.draw(EscapeAsk::Hold);
        assert!(!held(), "nothing is registered before the proxy is armed");
        escape.arm(HWND::default());
        assert!(held(), "a shown drawing holds Esc");
        let drag = escape
            .drag(HWND::default())
            .expect("a drag shares the drawing's Esc");
        assert!(escape.drag(HWND::default()).is_none(), "one drag at a time");
        escape.draw(EscapeAsk::Release);
        assert!(held(), "with the drawing cleared, the drag still holds Esc");
        drop(drag);
        assert!(!held(), "with neither, Esc is given back");
    }

    #[test]
    fn the_drawing_s_refused_escape_reaches_the_pump_under_its_keys_stamp() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        keys.keys.refuse_talk_escape.set(true);
        keys.escape.arm(HWND::default());
        escape(EscapeAsk::Hold);
        assert_eq!(heard(&told), [(1, EscapeRefused(true))]);
        keys.disarm(HWND::default());
        assert_eq!(
            heard(&told),
            [(1, EscapeRefused(false))],
            "the proxy going gives the refusal back with its Esc"
        );
    }

    #[test]
    fn the_pump_s_drawing_reaches_the_newest_keys_until_the_route_is_lost() {
        let told = wired(ready());
        escape(EscapeAsk::Hold);
        let keys = KeysUi::new().expect("wired");
        keys.escape.arm(HWND::default());
        assert!(
            plain_id(&keys.keys).is_some(),
            "keys made after the ask hold Esc once armed"
        );
        escape(EscapeAsk::Release);
        assert!(plain_id(&keys.keys).is_none());
        escape(EscapeAsk::Hold);
        assert!(told.close());
        tap(&keys, Instant::now());
        tap(&keys, Instant::now() + Duration::from_millis(100));
        assert!(
            plain_id(&keys.keys).is_none(),
            "a lost route gives Esc back"
        );
        escape(EscapeAsk::Hold);
        assert!(plain_id(&keys.keys).is_none(), "and takes no later ask");
    }

    /// A chord whose Warm send loses the hold gives the drawing's plain Esc back with it.
    /// Mutation: no `on_lost` call in `Hold::lose`.
    #[test]
    fn a_hold_lost_at_a_chord_gives_plain_escape_back() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        keys.escape.arm(HWND::default());
        escape(EscapeAsk::Hold);
        assert!(plain_id(&keys.keys).is_some(), "the drawing holds Esc");
        assert!(told.close());
        let at = Instant::now();
        for held in [Key::ChordFirst, Key::ChordSecond] {
            keys.deliver(key(held, Edge::Down), at);
        }
        assert!(
            plain_id(&keys.keys).is_none(),
            "the chord's failed Warm send gave it back"
        );
    }

    #[test]
    fn a_plain_escape_is_told_after_a_double_tap_and_a_released_hold() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        let at = Instant::now();
        keys.deliver(Event::Escape, at);
        assert_eq!(heard(&told), [(1, Escape(SpeechEscapeOwner::Outside))]);
        tap(&keys, at + LATER);
        tap(&keys, at + LATER + Duration::from_millis(100));
        assert_eq!(heard(&told), [(1, OpenInput)]);
        keys.deliver(Event::Escape, at + LATER * 2);
        assert_eq!(
            heard(&told),
            [
                (1, Escape(SpeechEscapeOwner::Outside)),
                (1, Ended(GestureId(2)))
            ],
            "after a double tap, whose stale end goes along"
        );
        let due = hold(&keys, at + LATER * 3);
        release(&keys, due);
        assert_eq!(
            heard(&told),
            [(1, Recognized(GestureId(3))), (1, Ended(GestureId(3)))]
        );
        keys.deliver(Event::Escape, due + LATER);
        let order: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).collect();
        assert!(
            matches!(
                order[..],
                [
                    NativeEvent::Keys {
                        effect: Escape(SpeechEscapeOwner::Outside),
                        ..
                    },
                    NativeEvent::Hold {
                        key: HoldKey::End {
                            gesture: GestureId(3),
                            reason: HoldEnd::Cancelled,
                            ..
                        },
                        ..
                    },
                    NativeEvent::Keys {
                        effect: Ended(GestureId(3)),
                        ..
                    },
                    ..
                ]
            ),
            "the press is told before the released hold's end, which would leave it a drawing to stop: {order:?}"
        );
    }

    /// A message ends the default's lease exactly when it moves the keys' shortcut epoch, as
    /// before the router took the fact, and does so with no delivery armed. Mutations: end the
    /// lease on every message; never end it.
    #[test]
    fn a_message_ends_the_lease_only_when_it_moves_the_keys_epoch() {
        use std::sync::atomic::Ordering;

        use kumochi_shell_core::input::shortcut::binding::{Route, Target};
        use windows::Win32::UI::WindowsAndMessaging::WM_USER;

        use crate::platform::shortcut::{ACTIVE, CLOSED_THROUGH};

        let _told = wired(ready());
        let _ratchet = Ratchet::at(7, 0);
        CLOSED_THROUGH.store(0, Ordering::SeqCst);
        let (route, _events) = async_channel::unbounded();
        shortcut::wire(route);
        shortcut::install(Route {
            serial: 7,
            target: Target::Default,
        });
        ACTIVE.store(u64::MAX - 1, Ordering::SeqCst);
        let shortcut::Legacy::Active(lease) = shortcut::legacy() else {
            panic!("the default's lease");
        };
        let keys = KeysUi::new().expect("wired");
        let window = Window::top_level();
        let epoch = keys.keys.shortcut_epoch();

        assert!(!keys.on_message(window.0, WM_USER, WPARAM(0), LPARAM(0)));
        assert_eq!(keys.keys.shortcut_epoch(), epoch);
        assert!(
            lease.current(),
            "a message that moves no epoch keeps the lease"
        );

        assert!(!keys.on_message(window.0, WM_INPUTLANGCHANGE, WPARAM(0), LPARAM(0)));
        assert_eq!(keys.keys.shortcut_epoch(), epoch + 1);
        assert!(!lease.current(), "a layout change's reset ends it");
    }

    #[test]
    fn a_plain_escape_is_told_while_the_talk_shortcut_is_suspended() {
        let told = wired(ready());
        let (route, _events) = async_channel::unbounded();
        shortcut::wire(route);
        assert!(
            matches!(shortcut::legacy(), shortcut::Legacy::Suspended),
            "a wired route that isn't live"
        );
        let keys = KeysUi::new().expect("wired");
        keys.deliver(Event::Escape, Instant::now());
        assert_eq!(heard(&told), [(1, Escape(SpeechEscapeOwner::Outside))]);
    }

    #[test]
    fn no_panel_and_a_panel_not_in_front_own_no_plain_escape() {
        assert!(!panel_owns_escape(), "no panel");
        let panel = Window::top_level();
        let _marker = panel_under(panel.0);
        assert_eq!(binding::panel(), Some(panel.0));
        assert!(!panel_owns_escape(), "a panel that isn't in front");
    }

    #[test]
    fn a_window_of_ours_in_front_gives_the_drawing_s_escape_back_and_another_app_takes_it_again() {
        let told = wired(ready());
        let keys = KeysUi::new().expect("wired");
        keys.escape.arm(HWND::default());
        escape(EscapeAsk::Hold);
        assert!(plain_id(&keys.keys).is_some());
        foreground(Front::Ours);
        assert!(
            plain_id(&keys.keys).is_none(),
            "ours in front takes Esc itself"
        );
        foreground(Front::Other);
        assert!(plain_id(&keys.keys).is_some(), "another app in front");
        foreground(Front::Ours);
        let later = KeysUi::new().expect("wired");
        later.escape.arm(HWND::default());
        assert!(
            plain_id(&later.keys).is_none(),
            "keys made while ours is in front follow it"
        );
        foreground(Front::Other);
        assert!(
            plain_id(&later.keys).is_some(),
            "and follow another app in front"
        );
        assert!(heard(&told).is_empty(), "no refusal");
    }
}
