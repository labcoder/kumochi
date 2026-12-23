//! The hold the dock's keys feed, shared by every system's keys. A hold recognized on a ready link
//! takes the talk Esc while its keys are down, and its key-down, collection generation and end go
//! to the pump's hold owner, which gives that Esc back through [`Hold::release_talk`] when it
//! refuses the hold. The pump hears each effect stamped with the keys that made it, over a route of
//! its own; once that route fails, the hold gives its Esc back and delivers nothing more. What
//! differs by system comes through [`ChordKeys`]; plain Esc is each system's own.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::ReleasePointer;
use kumochi_protocol::message::GestureId;
use kumochi_shell_core::escape::TalkEscape;
use kumochi_shell_core::input::hold::{Fence, HoldPresses, Intent};
use kumochi_shell_core::input::{Effect, Event, Gesture, TalkHeld};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::delivery::EventTime;
use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::barge::{self, Entered};
use kumochi_shell_core::voice::gates::CutView;

use crate::platform::shell::{HoldKey, KeyEffect, NativeEvent};
use crate::platform::shortcut::Lease;

/// The default route's talk shortcut as the keys see an event.
pub(crate) enum Legacy {
    Unwired,
    Suspended,
    Active(Lease),
}

/// What a system's dock keys lend the shared hold, on the UI thread.
pub(crate) trait ChordKeys {
    /// The talk Esc's registration.
    type Talk;
    /// Tries once for the talk Esc in `talk`: Esc with the chord's modifiers, held system-wide.
    /// It must register through [`TalkEscape::acquire`], so the refusal that sticks until the
    /// release stays there.
    fn take_talk(&self, talk: &mut TalkEscape<Self::Talk>) -> bool;
    /// Whether the last Esc given back is known to have gone back.
    fn escape_trusted(&self) -> bool;
    /// The default route's talk shortcut.
    fn legacy() -> Legacy;
    /// Where the pointer is as the keys see an event; none when it can't be read.
    fn pointer() -> Option<ReleasePointer>;
    /// The input stamp the brain reads with a hold's edges.
    fn input_stamp() -> u64;
}

/// One event's reduction: what the keys send after their own effects for it.
#[derive(Default)]
pub(crate) struct Delivered {
    /// The gesture's next deadline.
    pub(crate) deadline: Option<Instant>,
    /// A double tap's open, told after the event's plain Esc.
    pub(crate) open_input: Option<KeyEffect>,
}

/// The hold the dock's keys feed, one per UI thread for the process's life, so a rebuilt dock's
/// holds stay newer than any its link's gate has seen.
pub(crate) struct Hold<K: ChordKeys> {
    link: LinkHandle,
    route: Sender<NativeEvent>,
    fence: RefCell<Fence>,
    gesture: Cell<Gesture>,
    presses: Cell<HoldPresses>,
    talk: RefCell<TalkEscape<K::Talk>>,
    /// The hold whose keys took `talk`.
    talking: Cell<Option<GestureId>>,
    /// A key-down reached the pump since its gesture last disengaged.
    warm: Cell<bool>,
    /// The newest keys' stamp.
    stamp: Cell<u64>,
    /// The route to the pump failed: final.
    lost: Cell<bool>,
    /// What the system's keys let go of beside the hold when it is lost.
    on_lost: Box<dyn Fn()>,
    /// The pump's presented and drained runs, which a key-down may cut.
    cuts: CutView,
    /// What the chord's key-down read, kept through its recognition.
    entered: Cell<Option<Entered>>,
}

impl<K: ChordKeys> Hold<K> {
    /// Keeps the link, the route to the pump and the pump's cut reads, and runs `on_lost` once,
    /// as the hold is lost.
    pub(crate) fn new(
        link: LinkHandle,
        route: Sender<NativeEvent>,
        cuts: CutView,
        on_lost: impl Fn() + 'static,
    ) -> Self {
        Self {
            fence: RefCell::new(Fence::new(link.microphone_gate())),
            link,
            route,
            gesture: Cell::default(),
            presses: Cell::default(),
            talk: RefCell::default(),
            talking: Cell::new(None),
            warm: Cell::new(false),
            stamp: Cell::new(0),
            lost: Cell::new(false),
            on_lost: Box::new(on_lost),
            cuts,
            entered: Cell::new(None),
        }
    }

    /// The stamp for the next keys, newer than every earlier one; none once the hold is lost, so
    /// no later keys arm anything.
    pub(crate) fn next_stamp(&self) -> Option<u64> {
        let stamp = (!self.lost.get()).then(|| self.stamp.get() + 1)?;
        self.stamp.set(stamp);
        Some(stamp)
    }

    /// Whether the route to the pump failed.
    pub(crate) fn lost(&self) -> bool {
        self.lost.get()
    }

    /// A hold is engaged, or its input is still tracked.
    pub(crate) fn current(&self) -> bool {
        !self.lost.get() && (self.gesture.get().engaged() || self.link.tracks_input())
    }

    /// Whether the link is on its way out, so no input may start.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows dock pulls Kumo so far")
    )]
    pub(crate) fn stopping(&self) -> bool {
        self.link.is_quitting() || self.link.restarting()
    }

    /// Plain Esc ended Kumo's pull at `at`, before that ending is told. It ends a hold under way
    /// as any Esc does; else it revokes a released hold's tail and wants a fresh chord, so no key
    /// that was down through the pull starts one.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows dock pulls Kumo so far")
    )]
    pub(crate) fn pull_escape(&self, stamp: u64, keys: &K, at: EventTime) {
        let mut gesture = self.gesture.get();
        if gesture.engaged() {
            self.deliver(stamp, keys, Event::Escape, at);
            return;
        }
        if self.lost.get() {
            return;
        }
        let ended = gesture.reset();
        debug_assert!(
            ended.iter().all(Option::is_none),
            "a disengaged gesture has nothing to end"
        );
        self.gesture.set(gesture);
        self.presses.set(HoldPresses::default());
        self.entered.set(None);
        let session = self.link.link_generation();
        let hold = |key| self.send_hold(session, key);
        self.fence_input(Event::Escape, &[], hold, at.instant, K::input_stamp());
    }

    fn hold_stamp(&self, session: u64) -> Stamp {
        Stamp {
            target: (None, 0),
            session,
            choice: self.link.choice_revision(),
        }
    }

    fn send_hold(&self, session: u64, key: HoldKey) {
        let stamp = self.hold_stamp(session);
        self.send(NativeEvent::Hold { stamp, key });
    }

    /// Reduces `event`, tells the pump what it means and returns the gesture's next deadline. A
    /// recognized hold tries once for the talk Esc from `keys`: a taken one, or one that armed no
    /// generation, is told; a refused one's generation is retired here. The caller has told the
    /// screen watch of `event` first.
    #[expect(
        clippy::too_many_lines,
        reason = "one event's reduction, told in the order the pump hears it"
    )]
    pub(crate) fn deliver(&self, stamp: u64, keys: &K, event: Event, at: EventTime) -> Delivered {
        if self.lost.get() {
            return Delivered::default();
        }
        let permit = match K::legacy() {
            Legacy::Active(permit) => Some(permit),
            // Esc resets as Reset does, and a held Esc is the pump's whatever the route.
            Legacy::Suspended if !matches!(event, Event::Reset | Event::Escape) => {
                return Delivered::default();
            }
            Legacy::Unwired | Legacy::Suspended => None,
        };
        let mut presses = self.presses.get();
        presses.record(event, &at);
        let mut state = self.gesture.get();
        let session = self.link.link_generation();
        // Warm leaves in this reduction. A cut keeps the same read in Entered until recognition.
        let warm_offer = Cell::new(None);
        let delivery = self.fence.borrow_mut().reduce_with_keyboard_read(
            &mut state,
            event,
            at.instant,
            at.queued_press.filter(|_| !at.repeated_modifier),
            || {
                let link = &self.link;
                let entered = self.entered.get();
                let stamp = self.hold_stamp(session);
                let presented = if entered.is_none() {
                    let (run, offer) = self.cuts.at_down(session, stamp.choice);
                    warm_offer.set(offer);
                    run
                } else {
                    None
                };
                let entry = barge::enter(
                    entered,
                    stamp,
                    warm_offer.get(),
                    presented,
                    |run| link.hold_block(session, run),
                    || link.can_start_voice_gesture(session),
                )
                .filter(|_| presses.ready(|press| link.voice_ready_before(press)));
                self.entered.set(entry);
                entry.map(|_| session)
            },
            || at.recovery_time().ok(),
        );
        presses.release(event);
        self.presses.set(presses);
        self.gesture.set(state);
        let cut = match self.entered.get() {
            Some(Entered::Cut(cut)) => Some((cut.run, cut.classified, cut.offer)),
            _ => None,
        };
        let hold = |key| self.send_hold(session, key);
        self.fence_input(event, &delivery.intents, hold, at.instant, K::input_stamp());
        for intent in delivery.intents.into_iter().flatten() {
            let effect = match intent {
                // A chord that cuts speech takes no inhibit until that speech is quiet.
                Intent::Warm(_) if cut.is_some() => continue,
                Intent::Warm(gesture) => {
                    self.warm.set(true);
                    hold(HoldKey::Warm {
                        gesture,
                        qpc: K::input_stamp(),
                        offer: warm_offer.get(),
                    });
                    continue;
                }
                // One that armed no generation, as while the owner still holds the last one's,
                // takes no Esc: the owner hears it unarmed and says so.
                Intent::Recognized {
                    gesture,
                    generation,
                } => {
                    let taken = generation.is_ok()
                        && !self.lost.get()
                        && keys.take_talk(&mut self.talk.borrow_mut());
                    if let (Ok(generation), false) = (&generation, taken) {
                        generation.discard_unstarted().ok();
                        continue;
                    }
                    let effect = taken.then(|| {
                        self.talking.set(Some(gesture));
                        permit.map_or(KeyEffect::Recognized(gesture), |serial| {
                            KeyEffect::CheckedHold(serial, gesture)
                        })
                    });
                    hold(HoldKey::Recognized {
                        gesture,
                        generation,
                        qpc: K::input_stamp(),
                        checked: permit,
                        pointer: K::pointer(),
                        cut,
                    });
                    let Some(effect) = effect else { continue };
                    effect
                }
                Intent::End { gesture, cancelled } => {
                    self.give_talk_back();
                    hold(HoldKey::End {
                        gesture,
                        cancelled,
                        released_at: at.instant,
                        qpc: K::input_stamp(),
                        pointer: K::pointer(),
                        held: at.held,
                        continuous: at.layout_current() && keys.escape_trusted(),
                    });
                    KeyEffect::Ended(gesture)
                }
                Intent::Unavailable => continue,
            };
            self.send(NativeEvent::Keys { stamp, effect });
        }
        // What a key-down read is that chord's alone: the next chord reads the pair afresh.
        if !state.held() {
            self.entered.set(None);
        }
        if !state.engaged() && self.warm.replace(false) {
            hold(HoldKey::Disengaged);
        }
        let open_input = delivery
            .effects
            .contains(&Some(Effect::OpenInput))
            .then(|| permit.map_or(KeyEffect::OpenInput, KeyEffect::CheckedOpen));
        Delivered {
            deadline: state.deadline(),
            open_input,
        }
    }

    /// Fences queued PCM here, not when the pump gets to it: a cancelled end revokes its own
    /// hold's input, and a reset whichever is tracked, which may be a released hold's tail while
    /// a newer hold isn't tracked yet; the pump hears that hold ended cancelled.
    fn fence_input(
        &self,
        event: Event,
        intents: &[Option<Intent>],
        hold: impl Fn(HoldKey),
        at: Instant,
        qpc: u64,
    ) {
        let ends = || {
            intents.iter().flatten().filter_map(|intent| match intent {
                Intent::End { gesture, cancelled } => Some((*gesture, *cancelled)),
                _ => None,
            })
        };
        for (gesture, cancelled) in ends() {
            let _revoked = cancelled && self.link.revoke_input_of(gesture);
        }
        if matches!(event, Event::Reset | Event::Escape)
            && let Some(gesture) = self.link.revoke_tracked_input()
            && !ends().any(|(ended, _)| ended == gesture)
        {
            hold(HoldKey::End {
                gesture,
                cancelled: true,
                released_at: at,
                qpc,
                pointer: None,
                held: TalkHeld::default(),
                continuous: false,
            });
        }
    }

    /// Tells the pump `event`. A route that fails loses the hold.
    pub(crate) fn send(&self, event: NativeEvent) {
        if self.lost.get() || self.route.try_send(event).is_ok() {
            return;
        }
        self.lose();
    }

    /// Gives the talk Esc back; the hold delivers nothing more, no later keys get a stamp, and the
    /// first loss runs `on_lost`.
    pub(crate) fn lose(&self) {
        let first = !self.lost.replace(true);
        self.link.revoke_tracked_input();
        self.link.microphone_gate().cancel_current();
        self.give_talk_back();
        if first {
            (self.on_lost)();
        }
    }

    /// Gives the talk Esc back if `gesture`'s keys still hold it: the pump's owner refused that
    /// hold.
    pub(crate) fn release_talk(&self, gesture: GestureId) {
        if self.talking.get() == Some(gesture) {
            self.give_talk_back();
        }
    }

    fn give_talk_back(&self) {
        self.talk.borrow_mut().release();
        self.talking.set(None);
    }

    /// Whether a hold's keys hold the talk Esc.
    #[cfg(test)]
    pub(crate) fn talk_held(&self) -> bool {
        self.talk.borrow().held()
    }

    /// The hold whose keys took the talk Esc.
    #[cfg(test)]
    pub(crate) fn talking(&self) -> Option<GestureId> {
        self.talking.get()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use async_channel::Receiver;
    use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
    use kumochi_protocol::message::GestureId;
    use kumochi_shell_core::escape::TalkEscape;
    use kumochi_shell_core::input::{Edge, Event, Key};
    use kumochi_shell_core::link::LinkHandle;
    use kumochi_shell_core::platform::delivery::EventTime;
    use kumochi_shell_core::platform::microphone::MicError;
    use kumochi_shell_core::voice::gates::CutView;

    use super::{ChordKeys, Delivered, Hold, Legacy};
    use crate::platform::shell::{HoldKey, KeyEffect, NativeEvent};

    const POINTER: Option<ReleasePointer> = Some(ReleasePointer(PhysicalPoint([3, 4])));
    pub(crate) const STAMP: u64 = 77;

    thread_local! {
        static SUSPENDED: Cell<bool> = const { Cell::new(false) };
    }

    /// Keys whose talk Esc is refused or taken as asked.
    pub(crate) struct Fake {
        pub(crate) refuse: bool,
    }

    impl ChordKeys for Fake {
        type Talk = ();

        fn take_talk(&self, talk: &mut TalkEscape<()>) -> bool {
            talk.acquire(|| if self.refuse { Err(()) } else { Ok(()) })
                .is_ok()
        }

        fn escape_trusted(&self) -> bool {
            true
        }

        fn legacy() -> Legacy {
            if SUSPENDED.get() {
                Legacy::Suspended
            } else {
                Legacy::Unwired
            }
        }

        fn pointer() -> Option<ReleasePointer> {
            POINTER
        }

        fn input_stamp() -> u64 {
            STAMP
        }
    }

    fn wired(link: LinkHandle) -> (Hold<Fake>, Receiver<NativeEvent>) {
        let (route, told) = async_channel::unbounded();
        (Hold::new(link, route, CutView::default(), || {}), told)
    }

    fn ready() -> LinkHandle {
        LinkHandle::recording().0
    }

    pub(crate) fn deliver(hold: &Hold<Fake>, keys: &Fake, event: Event, at: Instant) -> Delivered {
        let at = EventTime::new(at)
            .with_queued_press(2)
            .with_keyboard_read(Ok);
        hold.deliver(1, keys, event, at)
    }

    pub(crate) fn chord(
        hold: &Hold<Fake>,
        keys: &Fake,
        edge: Edge,
        at: Instant,
    ) -> Option<Instant> {
        [Key::ChordFirst, Key::ChordSecond]
            .map(|key| deliver(hold, keys, Event::Key { key, edge }, at).deadline)[1]
    }

    pub(crate) fn told(told: &Receiver<NativeEvent>) -> Vec<NativeEvent> {
        std::iter::from_fn(|| told.try_recv().ok()).collect()
    }

    /// A suspended shortcut drops the chord's keys, but a reset and an Esc still end what is
    /// tracked. Mutations: drop every event while suspended; drop none.
    #[test]
    fn a_suspended_shortcut_drops_every_event_but_reset_and_escape() {
        SUSPENDED.set(true);
        for event in [Event::Reset, Event::Escape] {
            let link = ready();
            let (hold, heard) = wired(link.clone());
            let keys = Fake { refuse: false };
            assert_eq!(chord(&hold, &keys, Edge::Down, Instant::now()), None);
            assert!(told(&heard).is_empty(), "the chord's keys are dropped");
            link.track_input(GestureId(9));
            deliver(&hold, &keys, event, Instant::now());
            assert!(
                !link.input_is(GestureId(9)),
                "{event:?} revoked the tracked input"
            );
            let ends: Vec<_> = told(&heard)
                .into_iter()
                .filter_map(|told| match told {
                    NativeEvent::Hold {
                        key:
                            HoldKey::End {
                                gesture, cancelled, ..
                            },
                        ..
                    } => Some((gesture, cancelled)),
                    _ => None,
                })
                .collect();
            assert_eq!(ends, [(GestureId(9), true)]);
        }
        SUSPENDED.set(false);
    }

    /// Esc on a pull ends a hold under way once, revokes a released one's tail once, and either way
    /// wants a fresh chord. Mutations: drop the reset; tell the tail's end twice.
    #[test]
    fn a_pull_s_escape_ends_the_hold_or_its_tail_once_and_wants_a_fresh_chord() {
        for released in [false, true] {
            let link = ready();
            let (hold, heard) = wired(link.clone());
            let keys = Fake { refuse: false };
            let start = Instant::now();
            let due = chord(&hold, &keys, Edge::Down, start).expect("a deadline");
            deliver(&hold, &keys, Event::Deadline, due);
            link.track_input(GestureId(1));
            if released {
                chord(&hold, &keys, Edge::Up, due);
            }
            let ended = |told: Vec<NativeEvent>| {
                told.into_iter()
                    .filter(|told| {
                        matches!(
                            told,
                            NativeEvent::Hold {
                                key: HoldKey::End {
                                    cancelled: true,
                                    ..
                                },
                                ..
                            }
                        )
                    })
                    .count()
            };
            told(&heard);
            for ends in [1, 0] {
                hold.pull_escape(1, &keys, EventTime::new(due));
                assert_eq!(ended(told(&heard)), ends, "released: {released}");
            }
            assert!(!link.input_is(GestureId(1)) && !hold.talk_held());
            assert!(hold.gesture.get().blocked());
            assert!(!hold.stopping());
            assert!(link.begin_quit());
            assert!(hold.stopping());
        }
    }

    /// A double tap's open is returned for the keys to send after their own effects, never sent
    /// by the hold. Mutation: send it from the hold.
    #[test]
    fn a_double_tap_s_open_is_left_for_the_keys_to_send() {
        let (hold, heard) = wired(ready());
        let keys = Fake { refuse: false };
        let at = Instant::now();
        let mut opened = Vec::new();
        for at in [at, at + Duration::from_millis(100)] {
            for edge in [Edge::Down, Edge::Up] {
                for key in [Key::ChordFirst, Key::ChordSecond] {
                    opened.extend(deliver(&hold, &keys, Event::Key { key, edge }, at).open_input);
                }
            }
        }
        assert_eq!(opened, [KeyEffect::OpenInput]);
        let sent = told(&heard)
            .into_iter()
            .filter(|told| matches!(told, NativeEvent::Keys { .. }))
            .count();
        assert_eq!(sent, 0);
    }

    /// The keys' talk Esc, pointer and input stamp reach a recognized hold and its end; refused
    /// keys tell nothing. Mutations: take the Esc without asking the keys; no pointer at the end.
    #[test]
    fn a_recognized_hold_takes_its_keys_talk_escape_until_its_end() {
        for refuse in [false, true] {
            let (hold, heard) = wired(ready());
            let keys = Fake { refuse };
            let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
            deliver(&hold, &keys, Event::Deadline, due);
            assert_eq!(hold.talk_held(), !refuse);
            chord(&hold, &keys, Edge::Up, due);
            assert!(!hold.talk_held(), "given back with its keys");
            let told: Vec<_> = told(&heard)
                .into_iter()
                .filter_map(|told| match told {
                    NativeEvent::Keys { stamp, effect } => Some(format!("{stamp} {effect:?}")),
                    NativeEvent::Hold {
                        key:
                            HoldKey::Recognized {
                                gesture,
                                qpc,
                                pointer,
                                ..
                            },
                        ..
                    } => Some(format!("recognized {gesture:?} {qpc} {pointer:?}")),
                    NativeEvent::Hold {
                        key:
                            HoldKey::End {
                                gesture,
                                released_at,
                                qpc,
                                pointer,
                                ..
                            },
                        ..
                    } => {
                        assert_eq!(released_at, due, "the native callback stamps the end");
                        Some(format!("end {gesture:?} {qpc} {pointer:?}"))
                    }
                    _ => None,
                })
                .collect();
            let at = format!("{STAMP} {POINTER:?}");
            let expected = if refuse {
                vec![
                    format!("end {:?} {at}", GestureId(1)),
                    format!("1 {:?}", KeyEffect::Ended(GestureId(1))),
                ]
            } else {
                vec![
                    format!("recognized {:?} {at}", GestureId(1)),
                    format!("1 {:?}", KeyEffect::Recognized(GestureId(1))),
                    format!("end {:?} {at}", GestureId(1)),
                    format!("1 {:?}", KeyEffect::Ended(GestureId(1))),
                ]
            };
            assert_eq!(told, expected);
        }
    }

    /// The hold tells its keys once, at the first loss. Mutation: tell them at every loss.
    #[test]
    fn a_lost_hold_tells_its_keys_once() {
        let lost = Rc::new(Cell::new(0));
        let counted = Rc::clone(&lost);
        let (route, heard) = async_channel::unbounded();
        let hold = Hold::<Fake>::new(ready(), route, CutView::default(), move || {
            counted.set(counted.get() + 1);
        });
        assert!(heard.close());
        chord(&hold, &Fake { refuse: false }, Edge::Down, Instant::now());
        assert_eq!(lost.get(), 1, "the chord's failed send lost it");
        hold.lose();
        assert_eq!(lost.get(), 1);
    }

    /// A hold recognized on a live route has armed a generation and taken the talk Esc; losing
    /// the route retires that generation before a start can claim it, gives the Esc back and
    /// leaves nothing for later keys. Mutation: lose the route without cancelling the armed
    /// generation.
    #[test]
    fn losing_keys_retires_a_recognized_but_unstarted_hold() {
        let (hold, heard) = wired(ready());
        let keys = Fake { refuse: false };
        let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
        deliver(&hold, &keys, Event::Deadline, due);
        let generation = told(&heard)
            .into_iter()
            .find_map(|told| match told {
                NativeEvent::Hold {
                    key: HoldKey::Recognized { generation, .. },
                    ..
                } => Some(generation.expect("a recognized hold's generation")),
                _ => None,
            })
            .expect("a recognized hold");
        assert!(hold.talk_held(), "the recognized hold took the talk Esc");
        assert!(!generation.retired(), "armed, not yet started");

        hold.lose();

        assert!(
            generation.retired(),
            "retired before a start could claim it"
        );
        assert_eq!(generation.reserve().map(|_| ()), Err(MicError::Stale));
        assert!(!hold.talk_held(), "the talk Esc went back with the hold");
        assert_eq!(hold.next_stamp(), None, "no later keys get a stamp");
        let late = deliver(
            &hold,
            &keys,
            Event::Key {
                key: Key::ChordFirst,
                edge: Edge::Up,
            },
            due,
        );
        assert_eq!(
            (late.deadline, late.open_input),
            (None, None),
            "a late release tells nothing"
        );
        assert_eq!(
            chord(&hold, &keys, Edge::Down, due),
            None,
            "a fresh chord arms nothing"
        );
        assert!(told(&heard).is_empty(), "the lost hold told nothing more");
    }
}
