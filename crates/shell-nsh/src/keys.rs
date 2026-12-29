//! The hold the dock's keys feed, shared by every system's keys. The default chord comes through
//! [`Hold::deliver`] and a saved custom one through [`Hold::hear`]; everything after recognition is
//! the same. A hold recognized on a ready link takes the talk Esc while its keys are down, which only
//! a custom chord can do without, and its key-down, collection generation and end go to the pump's
//! hold owner, which gives that Esc back through [`Hold::release_talk`] when it refuses the hold. The
//! pump hears each effect stamped with the keys that made it, over a route of its own; once that
//! route fails, the hold gives its Esc back and delivers nothing more. What differs by system comes
//! through [`ChordKeys`]; plain Esc is each system's own.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{GestureId, ShortcutChord};
use kumochi_shell_core::escape::TalkEscape;
use kumochi_shell_core::input::hold::{Delivery, Fence, HoldPresses, Intent};
use kumochi_shell_core::input::shortcut::{self, Live, Wants};
use kumochi_shell_core::input::{Edge, Effect, Event, Key, NativeKeys, TalkHeld};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::delivery::EventTime;
use kumochi_shell_core::voice::barge::{self, Entered};
use kumochi_shell_core::voice::gates::CutView;
use kumochi_shell_core::voice::{Offer, Stamp};

use crate::platform::shell::{HoldEnd, HoldKey, KeyEffect, NativeEvent};
use crate::platform::shortcut::Lease;

/// The default route's talk shortcut as the keys see an event.
pub(crate) enum Legacy {
    Unwired,
    Suspended,
    Active(Lease),
    /// The saved custom chord's, which the default's keys don't feed.
    Custom(Lease),
}

/// What a system's dock keys lend the shared hold, on the UI thread.
pub(crate) trait ChordKeys {
    /// The talk Esc's registration.
    type Talk;
    /// Tries once for the talk Esc in `talk`: Esc with the modifiers of the default chord, or of the
    /// saved `custom` one, held system-wide.
    /// It must register through [`TalkEscape::acquire`], so the refusal that sticks until the
    /// release stays there.
    fn take_talk(&self, talk: &mut TalkEscape<Self::Talk>, custom: Option<ShortcutChord>) -> bool;
    /// Whether the last Esc given back is known to have gone back.
    fn escape_trusted(&self) -> bool;
    /// The live route's talk shortcut.
    fn legacy() -> Legacy;
    fn cancelled_check(&self, _sample: Option<[bool; 2]>) -> Option<[bool; 2]> {
        None
    }
    /// Where the pointer is as the keys see an event; none when it can't be read.
    fn pointer() -> Option<ReleasePointer>;
    /// The same at a release, with the display it's on where the system names one.
    fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
        Self::pointer().map(|pointer| (pointer, None))
    }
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

/// One reduction of either chord, as the pump is told of it.
struct Told {
    lost_release: bool,
    stamp: u64,
    session: u64,
    delivery: Delivery,
    permit: Option<Lease>,
    at: EventTime,
    /// The run a key-down may hold before its chord is recognized.
    offer: Option<Offer>,
    /// The chord is down.
    pressed: bool,
    /// The chord is down, or its first tap's window is still open.
    engaged: bool,
}

/// The hold the dock's keys feed, one per UI thread for the process's life, so a rebuilt dock's
/// holds stay newer than any its link's gate has seen.
pub(crate) struct Hold<K: ChordKeys> {
    link: LinkHandle,
    route: Sender<NativeEvent>,
    fence: RefCell<Fence>,
    gesture: Cell<NativeKeys>,
    presses: Cell<HoldPresses>,
    talk: RefCell<TalkEscape<K::Talk>>,
    /// The hold whose keys took `talk`.
    talking: Cell<Option<GestureId>>,
    line_end: Cell<Option<(GestureId, Arc<OnceLock<Instant>>)>>,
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
            line_end: Cell::default(),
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

    pub(crate) fn live(&self) -> Live {
        self.gesture.get().live
    }

    /// A hold is engaged, or its input is still tracked.
    pub(crate) fn current(&self) -> bool {
        !self.lost.get() && (self.live().engaged() || self.link.tracks_input())
    }

    /// Whether the link is on its way out, so no input may start.
    pub(crate) fn stopping(&self) -> bool {
        self.link.is_quitting() || self.link.restarting()
    }

    /// Plain Esc ended Kumo's pull at `at`, before that ending is told. It ends a hold under way
    /// as any Esc does; else it revokes a released hold's tail and wants a fresh chord, so no key
    /// that was down through the pull starts one.
    pub(crate) fn pull_escape(&self, stamp: u64, keys: &K, at: EventTime) {
        let mut gesture = self.gesture.get();
        if gesture.live.engaged()
            || (gesture.live.chord() != shortcut::DEFAULT
                && matches!(gesture.live.wants(), Wants::Keys(_)))
        {
            self.deliver(stamp, keys, Event::Escape, at, || None);
            return;
        }
        if self.lost.get() {
            return;
        }
        let ended = gesture.reset(at.instant);
        debug_assert!(
            ended.effects.iter().all(Option::is_none),
            "a disengaged gesture has nothing to end"
        );
        self.gesture.set(gesture);
        self.presses.set(HoldPresses::default());
        self.entered.set(None);
        let session = self.link.link_generation();
        let hold = |key| self.send_hold(session, key);
        self.fence_input(
            Event::Escape,
            &[],
            hold,
            at.heard_at,
            K::input_stamp(),
            || {},
        );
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
    /// screen watch of `event` first. `press`, the plain Esc `event` is, if any, is told once the
    /// input it cuts is revoked and before any end, so nothing more is sent for that hold and the
    /// pump still finds it pending: once it had ended, the same press would stop a drawing too.
    pub(crate) fn deliver(
        &self,
        stamp: u64,
        keys: &K,
        event: Event,
        at: EventTime,
        press: impl FnOnce() -> Option<KeyEffect>,
    ) -> Delivered {
        if self.lost.get() {
            return Delivered::default();
        }
        let permit = match K::legacy() {
            Legacy::Active(permit) => Some(permit),
            // Esc resets as Reset does, and a held Esc is the pump's whatever the route.
            Legacy::Suspended | Legacy::Custom(_)
                if !matches!(event, Event::Reset | Event::Escape) =>
            {
                return Delivered::default();
            }
            Legacy::Unwired | Legacy::Suspended | Legacy::Custom(_) => None,
        };
        let mut presses = self.presses.get();
        presses.record(event, &at);
        let mut state = self.gesture.get();
        if !event.breaks_continuity() && state.live.chord() != shortcut::DEFAULT {
            state.live = Live::new(shortcut::DEFAULT);
        }
        let before = state.live;
        let checked = match event {
            Event::Deadline => true,
            Event::Key { key, .. } => matches!(key, Key::ChordFirst | Key::ChordSecond),
            _ => false,
        };
        let session = self.link.link_generation();
        // Warm leaves in this reduction. A cut keeps the same read in Entered until recognition.
        let warm_offer = Cell::new(None);
        let delivery = self
            .fence
            .borrow_mut()
            .reduce_native(&mut state, event, at, || {
                self.enter(session, &warm_offer, || {
                    presses.ready(|press| self.link.voice_ready_before(press))
                })
            });
        presses.release(event);
        self.presses.set(presses);
        self.gesture.set(state);
        let hold = |key| self.send_hold(session, key);
        let told = || {
            if let Some(effect) = press() {
                self.send(NativeEvent::Keys { stamp, effect });
            }
        };
        let qpc = K::input_stamp();
        self.fence_input(event, &delivery.intents, hold, at.heard_at, qpc, told);
        if before.chord() == shortcut::DEFAULT
            && before.checking()
            && state.live.wants() == Wants::Neutral
            && let Some(down) = keys.cancelled_check(at.default_down)
        {
            state.forget_released(down);
            self.gesture.set(state);
        }
        let open_input = self.tell(
            Told {
                lost_release: checked && before.awaiting_release(),
                stamp,
                session,
                delivery,
                permit,
                at,
                offer: warm_offer.get(),
                pressed: state.live.pressed(),
                engaged: state.live.engaged(),
            },
            keys,
            |talk| keys.take_talk(talk, None),
        );
        Delivered {
            deadline: state.deadline(),
            open_input,
        }
    }

    /// Follows `chord` as the saved custom chord, from the next neutral.
    pub(crate) fn follow(&self, chord: ShortcutChord) {
        let mut state = self.gesture.get();
        state.live = Live::new(chord);
        self.gesture.set(state);
    }

    /// Reads `event` for the saved custom chord and tells the pump what it means; returns what the
    /// chord needs next. Its hold talks even when its Esc is refused, since any Esc the keys see
    /// cancels it; the app in front then gets that Esc too. Without the route's lease nothing
    /// starts and nothing opens.
    pub(crate) fn hear(&self, keys: &K, event: shortcut::Event, mut at: EventTime) -> Wants {
        let mut state = self.gesture.get();
        let mut live = state.live;
        if self.lost.get() || live.chord() == shortcut::DEFAULT {
            return Wants::Neutral;
        }
        let permit = match K::legacy() {
            Legacy::Custom(permit) => Some(permit),
            Legacy::Unwired | Legacy::Suspended | Legacy::Active(_) => None,
        };
        let admitted = live.admit(event, Instant::now());
        let lost_release = match event {
            shortcut::Event::Deadline { .. } => live.awaiting_release(),
            shortcut::Event::Key { id, edge, held, .. } => {
                let before = live.held().0;
                let missing = edge == Edge::Up
                    && before
                        .into_iter()
                        .flatten()
                        .any(|other| other != id && !held.0.contains(&Some(other)));
                before.contains(&Some(id)) && (admitted != event || missing)
            }
            _ => false,
        };
        let event = admitted;
        let reduced = live.observe(event, at.instant, at.queued_press);
        state.live = live;
        self.gesture.set(state);
        at.held = live.held();
        let session = self.link.link_generation();
        let warm_offer = Cell::new(None);
        let delivery = self
            .fence
            .borrow_mut()
            .reduce_shortcut(&reduced, event, || {
                permit.and_then(|_| {
                    self.enter(session, &warm_offer, || {
                        live.first_press()
                            .is_some_and(|press| self.link.voice_ready_before(press))
                    })
                })
            });
        for intent in delivery.intents.iter().flatten() {
            if let Intent::End { gesture, cancelled } = intent {
                let _revoked = *cancelled && self.link.revoke_input_of(*gesture);
            }
        }
        let stamp = self.stamp.get();
        let open_input = self.tell(
            Told {
                lost_release,
                stamp,
                session,
                delivery,
                permit,
                at,
                offer: warm_offer.get(),
                pressed: live.pressed(),
                engaged: live.engaged(),
            },
            keys,
            |talk| {
                keys.take_talk(talk, Some(live.chord()));
                true
            },
        );
        if let Some(effect) = open_input.filter(|_| permit.is_some()) {
            self.send(NativeEvent::Keys { stamp, effect });
        }
        live.wants()
    }

    /// The link's session, if a chord going down or recognized now may talk on it. A key-down reads
    /// what it may cut, which its recognition keeps.
    fn enter(
        &self,
        session: u64,
        offer: &Cell<Option<Offer>>,
        ready: impl FnOnce() -> bool,
    ) -> Option<u64> {
        let link = &self.link;
        let entered = self.entered.get();
        let stamp = self.hold_stamp(session);
        let presented = if entered.is_none() {
            let (run, read) = self.cuts.at_down(session, stamp.choice);
            offer.set(read);
            run
        } else {
            None
        };
        let entry = barge::enter(
            entered,
            stamp,
            offer.get(),
            presented,
            |run| link.hold_block(session, run),
            || link.can_start_voice_gesture(session),
        )
        .filter(|_| ready());
        self.entered.set(entry);
        entry.map(|_| session)
    }

    fn arm_line(&self, gesture: GestureId) -> Arc<OnceLock<Instant>> {
        let released_at = Arc::new(OnceLock::new());
        self.line_end.set(Some((gesture, Arc::clone(&released_at))));
        released_at
    }

    fn publish_release(&self, gesture: GestureId, at: Instant) {
        if let Some((id, edge)) = self.line_end.take()
            && id == gesture
        {
            edge.get_or_init(|| at);
        }
    }

    /// Tells the pump one reduction, in the order it hears it, and returns a double tap's open. A
    /// recognized hold is told once `take_talk` has its Esc, or when it armed no generation.
    fn tell(
        &self,
        told: Told,
        keys: &K,
        take_talk: impl Fn(&mut TalkEscape<K::Talk>) -> bool,
    ) -> Option<KeyEffect> {
        let Told {
            lost_release,
            stamp,
            session,
            delivery,
            permit,
            at,
            offer,
            pressed,
            engaged,
        } = told;
        let cut = match self.entered.get() {
            Some(Entered::Cut(cut)) => Some((cut.run, cut.classified, cut.offer)),
            _ => None,
        };
        let hold = |key| self.send_hold(session, key);
        for intent in delivery.intents.into_iter().flatten() {
            let effect = match intent {
                // A chord that cuts speech takes no inhibit until that speech is quiet.
                Intent::Warm(_) if cut.is_some() => {
                    hold(HoldKey::OverSpeech);
                    continue;
                }
                Intent::Warm(gesture) => {
                    self.warm.set(true);
                    hold(HoldKey::Warm {
                        gesture,
                        qpc: K::input_stamp(),
                        offer,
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
                        && take_talk(&mut self.talk.borrow_mut());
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
                        released_at: self.arm_line(gesture),
                        qpc: K::input_stamp(),
                        checked: permit,
                        pointer: K::pointer(),
                        cut,
                    });
                    let Some(effect) = effect else { continue };
                    effect
                }
                Intent::End { gesture, cancelled } => {
                    self.publish_release(gesture, at.heard_at);
                    self.give_talk_back();
                    // First, so a slow read of the pointer can't make an old release look fresh.
                    let qpc = K::input_stamp();
                    let pointed = K::pointed();
                    hold(HoldKey::End {
                        gesture,
                        reason: match (cancelled, lost_release) {
                            (false, _) => HoldEnd::Released,
                            (true, false) => HoldEnd::Cancelled,
                            (true, true) => HoldEnd::LostRelease,
                        },
                        released_at: at.heard_at,
                        qpc,
                        pointer: pointed.map(|(pointer, _)| pointer),
                        display: pointed.and_then(|(_, display)| display),
                        held: at.held,
                        continuous: at.layout_current() && keys.escape_trusted(),
                    });
                    KeyEffect::Ended(gesture)
                }
                Intent::Unavailable => continue,
            };
            self.send(NativeEvent::Keys { stamp, effect });
        }
        if delivery.unheard && permit.is_some() {
            let effect = KeyEffect::HoldUnheard;
            self.send(NativeEvent::Keys { stamp, effect });
        }
        // What a key-down read is that chord's alone: the next chord reads the pair afresh.
        if !pressed {
            self.entered.set(None);
        }
        if !engaged && self.warm.replace(false) {
            hold(HoldKey::Disengaged);
        }
        delivery
            .effects
            .contains(&Some(Effect::OpenInput))
            .then(|| permit.map_or(KeyEffect::OpenInput, KeyEffect::CheckedOpen))
    }

    /// Fences queued PCM here, not when the pump gets to it: a cancelled end revokes its own
    /// hold's input, and a reset whichever is tracked, which may be a released hold's tail while
    /// a newer hold isn't tracked yet; the pump hears that hold ended cancelled, after `revoked`.
    fn fence_input(
        &self,
        event: Event,
        intents: &[Option<Intent>],
        hold: impl Fn(HoldKey),
        at: Instant,
        qpc: u64,
        revoked: impl FnOnce(),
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
        let tail = matches!(event, Event::Reset | Event::Escape)
            .then(|| self.link.revoke_tracked_input())
            .flatten();
        revoked();
        if let Some(gesture) = tail
            && !ends().any(|(ended, _)| ended == gesture)
        {
            hold(HoldKey::End {
                gesture,
                reason: HoldEnd::Cancelled,
                released_at: at,
                qpc,
                pointer: None,
                display: None,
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
    use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
    use kumochi_protocol::message::{GestureId, ShortcutChord};
    use kumochi_shell_core::escape::TalkEscape;
    use kumochi_shell_core::input::shortcut::{self as custom, Modifier, Wants};
    use kumochi_shell_core::input::{Edge, Event, Key, PhysicalKey, TalkHeld};
    use kumochi_shell_core::link::LinkHandle;
    use kumochi_shell_core::platform::delivery::EventTime;
    use kumochi_shell_core::platform::microphone::MicError;
    use kumochi_shell_core::voice::gates::CutView;

    use super::{ChordKeys, Delivered, Hold, Legacy};
    use crate::platform::shell::{HoldEnd, HoldKey, KeyEffect, NativeEvent};
    use crate::platform::shortcut::Lease;

    const POINTER: Option<ReleasePointer> = Some(ReleasePointer(PhysicalPoint([3, 4])));
    const DISPLAY: Option<DisplayId> = DisplayId::new(5);
    pub(crate) const STAMP: u64 = 77;

    thread_local! {
        static SUSPENDED: Cell<bool> = const { Cell::new(false) };
        /// The saved custom chord's lease, once a test gives it one.
        static CUSTOM: Cell<Option<Lease>> = const { Cell::new(None) };
        /// The custom chord the last talk Esc was asked for.
        static ASKED: Cell<Option<ShortcutChord>> = const { Cell::new(None) };
        /// How far a release's read of the pointer has moved the input stamp on.
        static LATER: Cell<u64> = const { Cell::new(0) };
        static POINTER_TAKES: Cell<u64> = const { Cell::new(0) };
    }

    /// Keys whose talk Esc is refused or taken as asked.
    pub(crate) struct Fake {
        pub(crate) refuse: bool,
    }

    impl ChordKeys for Fake {
        type Talk = ();

        fn take_talk(&self, talk: &mut TalkEscape<()>, custom: Option<ShortcutChord>) -> bool {
            ASKED.set(custom);
            talk.acquire(|| if self.refuse { Err(()) } else { Ok(()) })
                .is_ok()
        }

        fn escape_trusted(&self) -> bool {
            true
        }

        fn cancelled_check(&self, sample: Option<[bool; 2]>) -> Option<[bool; 2]> {
            Some(sample.unwrap_or([true, false]))
        }

        fn legacy() -> Legacy {
            if let Some(lease) = CUSTOM.get() {
                Legacy::Custom(lease)
            } else if SUSPENDED.get() {
                Legacy::Suspended
            } else {
                Legacy::Unwired
            }
        }

        fn pointer() -> Option<ReleasePointer> {
            POINTER
        }

        fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
            LATER.set(LATER.get() + POINTER_TAKES.get());
            POINTER.map(|pointer| (pointer, DISPLAY))
        }

        fn input_stamp() -> u64 {
            STAMP + LATER.get()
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
        hold.deliver(1, keys, event, at, || None)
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
                                gesture, reason, ..
                            },
                        ..
                    } => Some((gesture, reason != HoldEnd::Released)),
                    _ => None,
                })
                .collect();
            assert_eq!(ends, [(GestureId(9), true)]);
        }
        SUSPENDED.set(false);
    }

    /// A plain Esc is told after the input it cuts is revoked and before the hold's cancelled end,
    /// for a hold whose keys are down and for a released one's tail. Mutations: tell the press
    /// before `fence_input`; tell it after.
    #[test]
    fn a_plain_escape_is_told_between_its_hold_s_revoke_and_its_end() {
        use kumochi_shell_core::escape::SpeechEscapeOwner;

        for released in [false, true] {
            let link = ready();
            let (hold, heard) = wired(link.clone());
            let keys = Fake { refuse: false };
            let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
            deliver(&hold, &keys, Event::Deadline, due);
            link.track_input(GestureId(1));
            if released {
                chord(&hold, &keys, Edge::Up, due);
            }
            told(&heard);
            let press = || {
                assert!(!link.input_is(GestureId(1)), "released {released}");
                assert!(told(&heard).is_empty(), "released {released}");
                Some(KeyEffect::Escape(SpeechEscapeOwner::Outside))
            };
            hold.deliver(1, &keys, Event::Escape, EventTime::new(due), press);
            let after = told(&heard);
            assert!(
                matches!(
                    after[..],
                    [
                        NativeEvent::Keys {
                            effect: KeyEffect::Escape(_),
                            ..
                        },
                        NativeEvent::Hold {
                            key: HoldKey::End {
                                gesture: GestureId(1),
                                reason: HoldEnd::Cancelled,
                                ..
                            },
                            ..
                        },
                        NativeEvent::Keys {
                            effect: KeyEffect::Ended(GestureId(1)),
                            ..
                        },
                        ..
                    ]
                ),
                "released {released}: {after:?}"
            );
        }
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
                                    reason: HoldEnd::Cancelled,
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

    /// Esc on a pull does the same to a custom hold. Mutation: ask only the default's gesture.
    #[test]
    fn a_pull_s_escape_ends_a_custom_hold_or_its_tail_once_and_wants_a_fresh_chord() {
        for released in [false, true] {
            let at = Instant::now();
            let link = ready();
            let (hold, heard) = following(link.clone(), at);
            let due = at + Duration::from_millis(300);
            custom_chord(&hold, Edge::Down, at);
            hear(&hold, proof(due), due);
            link.track_input(GestureId(1));
            if released {
                custom_chord(&hold, Edge::Up, due);
            }
            outcome(&heard);
            for ends in [vec![true], vec![]] {
                hold.pull_escape(1, &Fake { refuse: false }, EventTime::new(due));
                assert_eq!(outcome(&heard).1, ends, "released: {released}");
            }
            assert!(!link.input_is(GestureId(1)) && !hold.current());
            if !released {
                assert_eq!(custom_chord(&hold, Edge::Down, due), Wants::Neutral);
                assert_eq!(outcome(&heard), (vec![], vec![]));
            }
            CUSTOM.set(None);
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

    /// An end is stamped as its keys came up, however long the pointer takes to read, so the brain
    /// still refuses a late one. Mutation: read the stamp after the pointer.
    #[test]
    fn an_end_is_stamped_before_its_pointer_is_read() {
        let (hold, heard) = wired(ready());
        let keys = Fake { refuse: false };
        POINTER_TAKES.set(1000);
        let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
        deliver(&hold, &keys, Event::Deadline, due);
        chord(&hold, &keys, Edge::Up, due);
        let ends: Vec<_> = told(&heard)
            .into_iter()
            .filter_map(|told| match told {
                NativeEvent::Hold {
                    key: HoldKey::End { qpc, .. },
                    ..
                } => Some(qpc),
                _ => None,
            })
            .collect();
        assert_eq!((ends, LATER.get()), (vec![STAMP], 1000));
    }

    /// The end names the display its pointer was read on.
    /// Mutation: send none.
    #[test]
    fn an_end_names_the_display_its_pointer_was_read_on() {
        let (hold, heard) = wired(ready());
        let keys = Fake { refuse: false };
        let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
        deliver(&hold, &keys, Event::Deadline, due);
        chord(&hold, &keys, Edge::Up, due);
        let ends: Vec<_> = told(&heard)
            .into_iter()
            .filter_map(|told| match told {
                NativeEvent::Hold {
                    key:
                        HoldKey::End {
                            pointer, display, ..
                        },
                    ..
                } => Some((pointer, display)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [(POINTER, DISPLAY)]);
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

    const LEASE: Lease = Lease {
        serial: 5,
        epoch: 1,
    };

    /// A hold following left Ctrl+F6 on `LEASE`, past its neutral at `at`.
    fn following(link: LinkHandle, at: Instant) -> (Hold<Fake>, Receiver<NativeEvent>) {
        CUSTOM.set(Some(LEASE));
        let (hold, heard) = wired(link);
        hold.follow(ShortcutChord::new(1, Some(6)).expect("a chord"));
        assert_eq!(hear(&hold, custom::Event::Neutral, at), Wants::Chord);
        (hold, heard)
    }

    fn hear(hold: &Hold<Fake>, event: custom::Event, at: Instant) -> Wants {
        let at = EventTime::new(at).with_queued_press(2);
        hold.hear(&Fake { refuse: true }, event, at)
    }

    const CTRL: Option<PhysicalKey> = PhysicalKey::new(1);
    const F6: Option<PhysicalKey> = PhysicalKey::new(2);

    /// Left Ctrl and F6 going down in order, or F6 then left Ctrl coming up.
    fn custom_chord(hold: &Hold<Fake>, edge: Edge, at: Instant) -> Wants {
        custom_chord_at(hold, edge, EventTime::new(at))
    }

    fn custom_chord_at(hold: &Hold<Fake>, edge: Edge, at: EventTime) -> Wants {
        let ctrl = custom::Key::Modifier(Modifier::LeftControl);
        let f6 = custom::Key::Function(6);
        let steps = match edge {
            Edge::Down => [(CTRL, ctrl, [CTRL, None]), (F6, f6, [CTRL, F6])],
            Edge::Up => [(F6, f6, [CTRL, None]), (CTRL, ctrl, [None; 2])],
        };
        steps.map(|(id, key, [first, second])| {
            let event = custom::Event::Key {
                id: id.expect("a key"),
                key,
                edge,
                held: TalkHeld([first, second, None, None]),
            };
            hold.hear(&Fake { refuse: true }, event, at.with_queued_press(2))
        })[1]
    }

    fn proof(due: Instant) -> custom::Event {
        custom::Event::Deadline {
            due,
            held: TalkHeld([CTRL, F6, None, None]),
        }
    }

    #[test]
    fn a_coarse_release_date_sets_the_tap_window_but_not_the_screen_cutoff() {
        let now = Instant::now();
        let (hold, heard) = following(ready(), now);
        let window = Duration::from_millis(300);
        custom_chord(&hold, Edge::Down, now);
        let tap = now + Duration::from_millis(295);
        let late = |at| EventTime::new(at + Duration::from_millis(10)).with_occurrence(at);
        assert_eq!(
            custom_chord_at(&hold, Edge::Up, late(tap)),
            Wants::Keys(Some(tap + window))
        );
        let next = now + Duration::from_secs(1);
        custom_chord(&hold, Edge::Down, next);
        let due = next + window;
        hear(&hold, proof(due), due);
        let published = told(&heard)
            .into_iter()
            .find_map(|event| match event {
                NativeEvent::Hold {
                    key: HoldKey::Recognized { released_at, .. },
                    ..
                } => Some(released_at),
                _ => None,
            })
            .unwrap();
        let up = due + Duration::from_millis(20);
        custom_chord_at(&hold, Edge::Up, late(due + Duration::from_millis(10)));
        CUSTOM.set(None);
        assert_eq!(published.get(), Some(&up));
        assert!(
            matches!(ended(&heard), HoldKey::End { released_at, reason: HoldEnd::Released, .. } if released_at == up)
        );
    }

    #[derive(Clone, Copy, Debug)]
    pub(crate) enum Binding {
        Default,
        Custom,
    }

    fn missing(binding: Binding) -> (Hold<Fake>, Receiver<NativeEvent>, Instant) {
        let at = Instant::now();
        let due = at + Duration::from_millis(300);
        let check = due + Duration::from_millis(250);
        let keys = Fake { refuse: false };
        match binding {
            Binding::Default => {
                let (hold, heard) = wired(ready());
                chord(&hold, &keys, Edge::Down, at);
                for now in [due, check] {
                    let mut time = EventTime::new(now);
                    time.default_down = Some([true, now == due]);
                    hold.deliver(1, &keys, Event::Deadline, time, || None);
                }
                (hold, heard, check)
            }
            Binding::Custom => {
                let (hold, heard) = following(ready(), at);
                custom_chord(&hold, Edge::Down, at);
                hear(&hold, proof(due), due);
                let up = TalkHeld([None, F6, None, None]);
                hear(
                    &hold,
                    custom::Event::Deadline {
                        due: check,
                        held: up,
                    },
                    check,
                );
                (hold, heard, check)
            }
        }
    }

    pub(crate) fn after_missing_release(binding: Binding, interrupt: Option<Event>) -> HoldKey {
        let (hold, heard, check) = missing(binding);
        let due = check + Duration::from_millis(250);
        let keys = Fake { refuse: false };
        match (binding, interrupt) {
            (Binding::Default, None) => {
                let mut time = EventTime::new(due);
                time.default_down = Some([true, false]);
                hold.deliver(1, &keys, Event::Deadline, time, || None);
            }
            (Binding::Custom, None) => {
                hear(&hold, proof(due), due);
            }
            (Binding::Custom, Some(Event::Key { edge: Edge::Up, .. })) => {
                custom_chord(&hold, Edge::Up, check);
            }
            (Binding::Custom, Some(Event::Key { .. })) => {
                hear(&hold, custom::Event::Uncertain, check);
            }
            (_, Some(event)) => {
                deliver(&hold, &keys, event, check);
            }
        }
        CUSTOM.set(None);
        ended(&heard)
    }

    fn ended(heard: &Receiver<NativeEvent>) -> HoldKey {
        told(heard)
            .into_iter()
            .find_map(|event| match event {
                NativeEvent::Hold {
                    key: end @ HoldKey::End { .. },
                    ..
                } => Some(end),
                _ => None,
            })
            .expect("the hold ended")
    }

    #[test]
    fn a_saved_chord_distinguishes_a_missing_release_from_one_still_queued() {
        let ctrl = custom::Key::Modifier(Modifier::LeftControl);
        let f6 = custom::Key::Function(6);
        for (id, key, queued, expected) in [
            (CTRL, ctrl, F6, HoldEnd::Released),
            (F6, f6, CTRL, HoldEnd::Released),
            (F6, f6, None, HoldEnd::LostRelease),
        ] {
            let at = Instant::now();
            let (hold, heard) = following(ready(), at);
            custom_chord(&hold, Edge::Down, at);
            let due = at + Duration::from_millis(300);
            hear(&hold, proof(due), due);
            let release = custom::Event::Key {
                id: id.unwrap(),
                key,
                edge: Edge::Up,
                held: TalkHeld([queued, None, None, None]),
            };
            hear(&hold, release, due);
            CUSTOM.set(None);
            let HoldKey::End { reason, .. } = ended(&heard) else {
                unreachable!();
            };
            assert_eq!(reason, expected);
        }
    }

    /// The keys' effects told so far, and whether each hold's end was cancelled.
    fn outcome(heard: &Receiver<NativeEvent>) -> (Vec<KeyEffect>, Vec<bool>) {
        let (mut effects, mut ends) = (Vec::new(), Vec::new());
        for told in told(heard) {
            match told {
                NativeEvent::Keys { effect, .. } => effects.push(effect),
                NativeEvent::Hold {
                    key: HoldKey::End { reason, .. },
                    ..
                } => ends.push(reason != HoldEnd::Released),
                _ => {}
            }
        }
        (effects, ends)
    }

    /// A saved custom chord talks and opens Chat on its own lease through the default's path, even
    /// when its Esc is refused. Mutations: need the Esc; drop the lease from the effects; drop the
    /// open.
    #[test]
    fn a_custom_chord_talks_and_opens_chat_without_a_talk_escape() {
        let at = Instant::now();
        let (hold, heard) = following(ready(), at);
        let due = at + Duration::from_millis(300);
        assert_eq!(custom_chord(&hold, Edge::Down, at), Wants::Keys(Some(due)));
        let recheck = due + Duration::from_millis(250);
        assert_eq!(hear(&hold, proof(due), due), Wants::Keys(Some(recheck)));
        assert!(!hold.talk_held());
        assert_eq!(custom_chord(&hold, Edge::Up, due), Wants::Chord);
        let talked = [
            KeyEffect::CheckedHold(LEASE, GestureId(1)),
            KeyEffect::Ended(GestureId(1)),
        ];
        assert_eq!(outcome(&heard), (talked.to_vec(), vec![false]));

        for ms in [400, 500] {
            let at = at + Duration::from_millis(ms);
            custom_chord(&hold, Edge::Down, at);
            custom_chord(&hold, Edge::Up, at);
        }
        assert_eq!(
            outcome(&heard),
            (vec![KeyEffect::CheckedOpen(LEASE)], vec![])
        );
        CUSTOM.set(None);
    }

    /// A custom hold takes Esc with its own chord's modifiers, never the default's, until it is
    /// released, cancelled by an Esc the keys see, or reset by the claimed one. Mutations: ask for
    /// the default's; keep it past any of the ends.
    #[test]
    fn a_custom_hold_takes_its_own_chord_s_escape_until_its_end() {
        let keys = Fake { refuse: false };
        let ends: [fn(&Hold<Fake>, Instant); 3] = [
            |hold, at| {
                custom_chord(hold, Edge::Up, at);
            },
            |hold, at| {
                hear(hold, custom::Event::Uncertain, at);
            },
            |hold, at| {
                deliver(hold, &Fake { refuse: false }, Event::Reset, at);
            },
        ];
        for end in ends {
            let at = Instant::now();
            let (hold, _heard) = following(ready(), at);
            let due = at + Duration::from_millis(300);
            custom_chord(&hold, Edge::Down, at);
            assert!(!hold.talk_held(), "not before the hold is recognized");
            hold.hear(&keys, proof(due), EventTime::new(due));
            assert!(hold.talk_held());
            assert_eq!(ASKED.take(), ShortcutChord::new(1, Some(6)).ok());
            end(&hold, due);
            assert!(!hold.talk_held());
            CUSTOM.set(None);
        }
        let (hold, _heard) = wired(ready());
        let due = chord(&hold, &keys, Edge::Down, Instant::now()).expect("a deadline");
        ASKED.set(ShortcutChord::new(1, Some(6)).ok());
        deliver(&hold, &keys, Event::Deadline, due);
        assert_eq!(ASKED.take(), None, "the default asks for its own");
    }

    /// While a custom chord is live the default's keys do nothing. Mutation: feed them the hold.
    #[test]
    fn the_default_does_nothing_while_a_custom_chord_is_live() {
        let at = Instant::now();
        let (hold, heard) = following(ready(), at);
        let keys = Fake { refuse: false };
        assert_eq!(chord(&hold, &keys, Edge::Down, at), None);
        chord(&hold, &keys, Edge::Up, at);
        assert!(told(&heard).is_empty());
        CUSTOM.set(None);
    }

    /// A reset or an Esc ends a custom hold, cancelled, and its keys still down can't start or
    /// finish anything until every key has been up. Mutations: leave the recognizer holding; end
    /// it as released.
    #[test]
    fn a_reset_or_an_escape_cancels_a_custom_hold_until_the_next_neutral() {
        for event in [Event::Reset, Event::Escape] {
            let at = Instant::now();
            let (hold, heard) = following(ready(), at);
            let due = at + Duration::from_millis(300);
            custom_chord(&hold, Edge::Down, at);
            hear(&hold, proof(due), due);
            outcome(&heard);
            deliver(&hold, &Fake { refuse: false }, event, due);
            assert_eq!(
                outcome(&heard),
                (vec![KeyEffect::Ended(GestureId(1))], vec![true]),
                "{event:?}"
            );
            assert!(!hold.current());
            assert_eq!(custom_chord(&hold, Edge::Up, due), Wants::Neutral);
            assert_eq!(custom_chord(&hold, Edge::Down, due), Wants::Neutral);
            assert_eq!(outcome(&heard), (vec![], vec![]));
            assert_eq!(hear(&hold, custom::Event::Neutral, due), Wants::Chord);
            assert!(matches!(
                custom_chord(&hold, Edge::Down, due),
                Wants::Keys(Some(_))
            ));
            CUSTOM.set(None);
        }
    }

    #[test]
    fn a_repeat_during_the_release_grace_neither_cancels_nor_renews_it() {
        for release in [true, false] {
            let (hold, heard) = wired(ready());
            let keys = Fake { refuse: false };
            let due = chord(&hold, &keys, Edge::Down, Instant::now()).unwrap();
            let sample = |due, down| {
                let mut at = EventTime::new(due);
                at.default_down = Some(down);
                hold.deliver(1, &keys, Event::Deadline, at, || None)
                    .deadline
            };
            let check = sample(due, [true; 2]).unwrap();
            let next = sample(check, [false, true]).unwrap();
            outcome(&heard);
            for key in [Key::ChordSecond, Key::ChordFirst] {
                let mut at = EventTime::new(check + Duration::from_millis(10));
                at.repeated_modifier = true;
                let repeat = Event::Key {
                    key,
                    edge: Edge::Down,
                };
                assert_eq!(
                    hold.deliver(1, &keys, repeat, at, || None).deadline,
                    Some(next)
                );
            }
            assert_eq!(outcome(&heard), (vec![], vec![]));
            if release {
                chord(&hold, &keys, Edge::Up, check + Duration::from_millis(20));
            } else {
                assert_eq!(sample(next, [false, true]), None);
            }
            assert_eq!(outcome(&heard).1, [!release]);
        }
    }

    #[test]
    fn another_key_ends_the_check_without_stranding_a_missing_modifier() {
        let (hold, heard, check) = missing(Binding::Default);
        let keys = Fake { refuse: false };
        let other = Key::Other(PhysicalKey::new(7).unwrap());
        for (key, edge) in [
            (other, Edge::Down),
            (other, Edge::Up),
            (Key::ChordFirst, Edge::Up),
        ] {
            deliver(&hold, &keys, Event::Key { key, edge }, check);
        }
        assert_eq!(outcome(&heard).1, [true]);
        let due = chord(&hold, &keys, Edge::Down, check).expect("a fresh chord");
        deliver(&hold, &keys, Event::Deadline, due);
        assert_eq!(outcome(&heard).0, [KeyEffect::Recognized(GestureId(2))]);
    }

    #[test]
    fn a_default_hold_whose_release_is_lost_is_cancelled() {
        let link = ready();
        let (hold, heard) = wired(link.clone());
        let keys = Fake { refuse: false };
        let mut due = chord(&hold, &keys, Edge::Down, Instant::now()).unwrap();
        let sample = |due, down| {
            let mut at = EventTime::new(due);
            at.default_down = down;
            hold.deliver(1, &keys, Event::Deadline, at, || None)
                .deadline
        };
        let mut next = sample(due, Some([true; 2]));
        assert!(hold.talk_held());
        link.track_input(GestureId(1));
        outcome(&heard);
        for down in [Some([true, false]), None, Some([false; 2])] {
            assert_eq!(outcome(&heard), (vec![], vec![]));
            due += Duration::from_millis(250);
            assert_eq!(next, Some(due));
            next = sample(due, down);
        }
        assert_eq!(
            outcome(&heard),
            (vec![KeyEffect::Ended(GestureId(1))], vec![true])
        );
        assert_eq!(next, None);
        assert!(!link.input_is(GestureId(1)));
        assert!(!hold.talk_held());
        assert!(!hold.current());
    }

    #[test]
    fn restoring_the_default_needs_a_fresh_chord_and_takes_its_own_escape() {
        let at = Instant::now();
        let (hold, heard) = following(ready(), at);
        let keys = Fake { refuse: false };
        custom_chord(&hold, Edge::Down, at);
        deliver(&hold, &keys, Event::Reset, at);
        CUSTOM.set(None);
        outcome(&heard);
        let due = chord(&hold, &keys, Edge::Down, at).unwrap();
        ASKED.set(ShortcutChord::new(1, Some(6)).ok());
        deliver(&hold, &keys, Event::Deadline, due);
        assert_eq!(ASKED.take(), None);
        assert!(hold.talk_held());
        assert_eq!(outcome(&heard).0, [KeyEffect::Recognized(GestureId(2))]);
    }

    #[test]
    fn a_default_hold_no_sample_can_see_ends_on_release() {
        let (hold, heard) = wired(ready());
        let keys = Fake { refuse: false };
        let mut due = chord(&hold, &keys, Edge::Down, Instant::now()).unwrap();
        for _ in 0..4 {
            let mut at = EventTime::new(due);
            at.default_down = Some([false, true]);
            due = hold
                .deliver(1, &keys, Event::Deadline, at, || None)
                .deadline
                .unwrap();
        }
        assert!(hold.talk_held());
        chord(&hold, &keys, Edge::Up, due);
        assert_eq!(outcome(&heard).1, [false]);
    }

    /// A custom hold whose release is never told ends cancelled, so nothing it heard is sent.
    /// Mutations: never ask for the keys again; end it as released.
    #[test]
    fn a_custom_hold_whose_release_is_lost_is_cancelled() {
        let at = Instant::now();
        let (hold, heard) = following(ready(), at);
        custom_chord(&hold, Edge::Down, at);
        let mut due = at + Duration::from_millis(300);
        let mut wants = hear(&hold, proof(due), due);
        outcome(&heard);
        for _ in 0..2 {
            assert_eq!(outcome(&heard), (vec![], vec![]));
            due += Duration::from_millis(250);
            assert_eq!(wants, Wants::Keys(Some(due)));
            let none = TalkHeld::default();
            wants = hear(&hold, custom::Event::Deadline { due, held: none }, due);
        }
        assert_eq!(
            outcome(&heard),
            (vec![KeyEffect::Ended(GestureId(1))], vec![true])
        );
        assert_eq!(wants, Wants::Neutral);
        assert!(!hold.current());
        CUSTOM.set(None);
    }

    /// A release read only after its missing key was due to be proved again cancels the hold.
    /// Mutation: take the release.
    #[test]
    fn a_release_read_after_the_grace_ends_the_custom_hold_cancelled() {
        let Some(at) = Instant::now().checked_sub(Duration::from_secs(5)) else {
            return;
        };
        let (hold, heard) = following(ready(), at);
        custom_chord(&hold, Edge::Down, at);
        let due = at + Duration::from_millis(300);
        hear(&hold, proof(due), due);
        let due = due + Duration::from_millis(250);
        let none = TalkHeld::default();
        hear(&hold, custom::Event::Deadline { due, held: none }, due);
        outcome(&heard);
        custom_chord(&hold, Edge::Up, due);
        assert_eq!(
            outcome(&heard),
            (vec![KeyEffect::Ended(GestureId(1))], vec![true])
        );
        CUSTOM.set(None);
    }

    /// A doubt during a custom hold, such as another key or an Esc the keys see, cancels it and
    /// revokes what it heard, so nothing is sent. Mutations: end it as released; keep its input.
    #[test]
    fn a_doubt_cancels_a_custom_hold_and_revokes_its_input() {
        let at = Instant::now();
        let link = ready();
        let (hold, heard) = following(link.clone(), at);
        let due = at + Duration::from_millis(300);
        custom_chord(&hold, Edge::Down, at);
        hear(&hold, proof(due), due);
        outcome(&heard);
        link.track_input(GestureId(1));
        assert_eq!(hear(&hold, custom::Event::Uncertain, due), Wants::Neutral);
        assert_eq!(
            outcome(&heard),
            (vec![KeyEffect::Ended(GestureId(1))], vec![true])
        );
        assert!(!link.input_is(GestureId(1)));
        assert_eq!(custom_chord(&hold, Edge::Down, due), Wants::Neutral);
        assert_eq!(outcome(&heard), (vec![], vec![]));
        CUSTOM.set(None);
    }

    /// Without its lease a custom chord neither talks nor opens Chat. Mutations: start without
    /// the lease; open without it.
    #[test]
    fn a_custom_chord_without_its_lease_does_nothing() {
        let at = Instant::now();
        let (hold, heard) = following(ready(), at);
        CUSTOM.set(None);
        SUSPENDED.set(true);
        let due = at + Duration::from_millis(300);
        custom_chord(&hold, Edge::Down, at);
        hear(&hold, proof(due), due);
        custom_chord(&hold, Edge::Up, due);
        for ms in [400, 500] {
            let at = at + Duration::from_millis(ms);
            custom_chord(&hold, Edge::Down, at);
            custom_chord(&hold, Edge::Up, at);
        }
        assert_eq!(outcome(&heard), (vec![], vec![]));
        SUSPENDED.set(false);
    }

    /// A hold with no connection tells the pump so once, under its lease, and takes no Esc, gesture
    /// or microphone; its double tap still opens. Mutations: tell nothing; tell it without the
    /// lease; warm it.
    #[test]
    fn a_hold_with_no_connection_is_told_as_unheard_alone() {
        for leased in [true, false] {
            let at = Instant::now();
            let (hold, heard) = following(LinkHandle::detached(), at);
            if !leased {
                CUSTOM.set(None);
                SUSPENDED.set(true);
            }
            let keys = Fake { refuse: false };
            let due = at + Duration::from_millis(300);
            custom_chord(&hold, Edge::Down, at);
            hold.hear(&keys, proof(due), EventTime::new(due));
            assert!(!hold.talk_held());
            custom_chord(&hold, Edge::Up, due);
            for ms in [400, 500] {
                let at = at + Duration::from_millis(ms);
                custom_chord(&hold, Edge::Down, at);
                custom_chord(&hold, Edge::Up, at);
            }
            let told: Vec<_> = told(&heard)
                .into_iter()
                .map(|told| match told {
                    NativeEvent::Keys { effect, .. } => effect,
                    other => panic!("only key effects: {other:?}"),
                })
                .collect();
            let expected = [KeyEffect::HoldUnheard, KeyEffect::CheckedOpen(LEASE)];
            assert_eq!(told, if leased { &expected[..] } else { &[] });
            CUSTOM.set(None);
            SUSPENDED.set(false);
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
