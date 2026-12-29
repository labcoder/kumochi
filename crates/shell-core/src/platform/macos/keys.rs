//! The Mac's keyboard behind a listen-only session event tap on the main run loop, and the
//! keyboard clock that stamps the voice's readiness and a hold's queued presses. The tap hands
//! each event to the talk chord's `mac_keys::Chord::decode`, and each gesture event it means to
//! the hold's `Deliver`, with the deadline it returns kept on one timer. It never prompts: Input Monitoring is read with
//! a preflight, and without it nothing is made. How it fits: docs/development/input.md, "The
//! Mac's event tap".

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::Instant;

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplicationDidBecomeActiveNotification, NSWorkspace,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopTimer,
    CFRunLoopTimerContext, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
    CGPreflightListenEventAccess, CGRequestListenEventAccess,
};
use objc2_foundation::NSNotificationCenter;

use super::desktop::Observer;
use super::screen_watch;
use kumochi_protocol::message::ShortcutChord;

use crate::input::Event;
use crate::input::shortcut::{self, Wants};
use crate::platform::delivery::{Deliver, EventTime, Refusal};
use crate::platform::mac_focused::{self, Focused, Seen};
use crate::platform::mac_keys::{self, Flags, Raw};

unsafe extern "C" {
    /// libSystem's nanoseconds on `clock`, or 0 when it can't be read.
    fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// Whether any process has secure keyboard entry on.
    fn IsSecureEventInputEnabled() -> u8;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    /// `IOKit`'s answer for a HID access request type, read without prompting.
    fn IOHIDCheckAccess(request: u32) -> u32;
}

/// `kIOHIDRequestTypeListenEvent`: Input Monitoring.
const LISTEN_EVENT: u32 = 1;
/// `kIOHIDAccessTypeUnknown`: the user hasn't answered Input Monitoring's prompt.
const UNANSWERED: u32 = 2;

/// Input Monitoring for this process, read without prompting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListenAccess {
    pub granted: bool,
    /// The user hasn't answered macOS's alert, which it shows once.
    pub unanswered: bool,
}

/// Reads Input Monitoring now; any thread, never prompts.
pub fn listen_access() -> ListenAccess {
    ListenAccess {
        granted: CGPreflightListenEventAccess(),
        // SAFETY: a plain query that takes a request type and never prompts.
        unanswered: unanswered(unsafe { IOHIDCheckAccess(LISTEN_EVENT) }),
    }
}

/// Whether IO Kit's `access` says macOS can still show its alert: only an unanswered one.
fn unanswered(access: u32) -> bool {
    access == UNANSWERED
}

/// Shows macOS's own Input Monitoring alert. Only a user's press calls this: the tap only ever
/// reads the grant.
pub fn request_listen() {
    CGRequestListenEventAccess();
}

thread_local! {
    /// The tap made on this thread, while it lives.
    static MADE: RefCell<Weak<Tap>> = const { RefCell::new(Weak::new()) };
}

/// Whether the tap made on this thread hears what is typed now, as the screen watch needs before
/// it takes a quiet keyboard for an unchanged screen: the tap lives and still has its keys, its
/// port is enabled, Input Monitoring reads granted now, and secure input, which hides what is
/// typed from it, is off. Only a read: a revoke or a disabled port may come before its notice,
/// and the tap's own check acts on it.
pub(super) fn hears() -> bool {
    let hears = |tap: Rc<Tap>| {
        !tap.gone.get() && (tap.granted)() && tap.port.get().is_some_and(|port| port.enabled())
    };
    MADE.with_borrow(|tap| tap.upgrade().is_some_and(hears)) && !secure_input()
}

/// The tap's event mask: key down, key up and flags changed.
const LISTENED: u64 =
    1 << CGEventType::KeyDown.0 | 1 << CGEventType::KeyUp.0 | 1 << CGEventType::FlagsChanged.0;
/// A fire date past any the timer is set to: it sleeps until it is.
const NEVER: f64 = 1.0e10;

/// A Mac key code is a physical position and no layout synthesizes a chord key, as Windows'
/// right-Alt layouts do with a left Ctrl, so an event's layout is always current. A hold's end can
/// then be continuous, which a hold needs to send a screenshot.
pub(crate) const fn layout_current(_: Option<crate::platform::delivery::KeyLayout>) -> bool {
    true
}

/// Nanoseconds since boot, not counting sleep: `CLOCK_UPTIME_RAW`, the clock `Instant` reads
/// here. A key event's `CGEventTimestamp` is taken to count the same nanoseconds, as
/// `CGEventTypes.h` says, unscaled: were it mach ticks, a press would read as before the voice was
/// ready and no hold would start. 0 when it can't be read, which no readiness check admits.
pub(crate) fn keyboard_ticks() -> u64 {
    // SAFETY: takes a clock id by value and touches no memory of ours.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) }
}

/// The input stamp the brain reads with a hold's edges: `CLOCK_MONOTONIC_RAW` nanoseconds, a clock
/// of its own that is never compared with the keyboard's.
pub fn input_stamp() -> u64 {
    // SAFETY: takes a clock id by value and touches no memory of ours.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_MONOTONIC_RAW) }
}

/// Why the keys couldn't be heard, or stopped being heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeysRefused {
    /// Input Monitoring isn't granted, or was revoked.
    #[error("Input Monitoring isn't granted")]
    NotGranted,
    /// The event tap, or what runs it, couldn't be made.
    #[error("the event tap couldn't be made")]
    Tap,
    /// The system disabled the tap and it couldn't be enabled again.
    #[error("the event tap was disabled and can't be re-enabled")]
    Disabled,
}

/// The tap's mach port as the tap's checks and teardown use it, which a test can stand in for.
pub(crate) trait Port {
    /// Enables the tap.
    fn enable(&self);
    /// Disables the tap.
    fn disable(&self);
    /// Whether the tap is enabled.
    fn enabled(&self) -> bool;
    /// Ends the port: no event or check reaches the tap after it.
    fn invalidate(&self);
}

impl Port for CFRetained<CFMachPort> {
    fn enable(&self) {
        CGEvent::tap_enable(self, true);
    }

    fn disable(&self) {
        CGEvent::tap_enable(self, false);
    }

    fn enabled(&self) -> bool {
        CGEvent::tap_is_enabled(self)
    }

    fn invalidate(&self) {
        CFMachPort::invalidate(self);
    }
}

/// The Mac's keyboard behind a listen-only session event tap on the main run loop, until it drops:
/// that ends the gesture with a `Reset` and tears the tap down.
pub struct MacKeys {
    tap: Rc<Tap>,
}

impl std::fmt::Debug for MacKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacKeys").finish_non_exhaustive()
    }
}

/// What the tap's callbacks share. Its address is the tap's and the timer's context, so it stays
/// put in its `Rc` until both are invalidated.
struct Tap {
    deliver: Deliver,
    checking_hold: fn() -> bool,
    /// Told once when the keys can no longer be heard; nothing is delivered after it.
    lost: Box<dyn Fn(KeysRefused)>,
    /// Whether Input Monitoring is granted now.
    granted: Box<dyn Fn() -> bool>,
    gone: Cell<bool>,
    /// The flags last seen, seeded from the keyboard's at arm, so a chord already down makes no
    /// press.
    prev: Cell<Flags>,
    deadline: Cell<Option<Instant>>,
    port: OnceCell<Box<dyn Port>>,
    source: OnceCell<CFRetained<CFRunLoopSource>>,
    timer: OnceCell<CFRetained<CFRunLoopTimer>>,
    observers: RefCell<Vec<Observer>>,
    /// What else reads the keys: a focused shortcut editor's attempt, or the saved custom chord.
    scope: RefCell<Option<Scope>>,
}

/// A focused shortcut editor reading the keys while `front` says its window is key, or the saved
/// custom chord reading them from any app.
struct Scope {
    focused: Focused,
    front: Box<dyn Fn() -> bool>,
    tell: Box<dyn Fn(shortcut::Event, EventTime) -> Wants>,
    wants: Wants,
}

impl Scope {
    fn seen(&self, stamp: Option<u64>) -> Seen {
        let now = keyboard_ticks();
        Seen {
            front: (self.front)(),
            secure: secure_input(),
            stamp,
            now,
        }
    }

    /// Tells what `raw`, stamped `stamp` and heard at `at`, means, at the time it happened.
    fn read(&mut self, raw: Raw, stamp: Option<u64>, at: Instant) {
        let seen = self.seen(stamp);
        let event = if self.focused.live {
            self.focused.hear(raw, seen, self.wants, key_down)
        } else {
            self.focused.read(raw, seen, keyboard_neutral, key_down)
        };
        if let Some(event) = event {
            self.tell(event, seen, at);
        }
    }

    fn fire(&mut self, now: Instant) {
        let Some(due) = self.deadline().filter(|&due| due <= now) else {
            return;
        };
        let flags = || Flags(CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).0);
        let seen = self.seen(None);
        match self.focused.deadline(due, seen, flags, key_down) {
            Some(proof) => self.tell(proof, seen, now),
            None => self.wants = Wants::Keys(None),
        }
    }

    /// Proves the keys neutral for the saved chord, if it waits for that.
    fn rearm(&mut self, at: Instant) {
        if self.focused.live && self.wants == Wants::Neutral {
            let seen = self.seen(None);
            if let Some(event) = self.focused.rearm(seen, keyboard_neutral) {
                self.tell(event, seen, at);
            }
        }
    }

    fn tell(&mut self, event: shortcut::Event, seen: Seen, at: Instant) {
        let age = seen
            .stamp
            .and_then(|stamp| mac_focused::age(stamp, seen.now));
        let occurred = age.and_then(|age| at.checked_sub(age)).unwrap_or(at);
        let mut time = EventTime::new(at).with_occurrence(occurred);
        time.queued_press = seen.stamp;
        self.wants = (self.tell)(event, time);
    }

    fn deadline(&self) -> Option<Instant> {
        match self.wants {
            Wants::Keys(due) => due,
            Wants::Neutral | Wants::Chord => None,
        }
    }

    /// When the timer fires next for this reader: at its deadline, and while the saved chord's
    /// keys are down, at the next grant tick if that comes first.
    fn next_fire(&self, now: Instant) -> Option<Instant> {
        let tick = (self.focused.live && matches!(self.wants, Wants::Keys(_)))
            .then(|| now + mac_keys::TICK);
        self.deadline().into_iter().chain(tick).min()
    }
}

impl MacKeys {
    /// Hears the keyboard through an event tap if Input Monitoring is already granted: each gesture
    /// event goes to `deliver`, and `lost` is told once if the keys stop being heard. Never
    /// prompts.
    ///
    /// # Errors
    /// `NotGranted` without the grant, before anything is made; `Tap` when the tap or its run loop
    /// source or timer can't be made.
    pub fn arm(
        mtm: MainThreadMarker,
        deliver: Deliver,
        lost: Box<dyn Fn(KeysRefused)>,
        checking_hold: fn() -> bool,
    ) -> Result<Self, KeysRefused> {
        admit(granted, || {
            Self::make(deliver, lost, mtm, checking_hold).map_err(|why| blame(why, granted))
        })
    }

    /// Keys with no tap, timer or observer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn portless(
        deliver: Deliver,
        lost: Box<dyn Fn(KeysRefused)>,
        checking_hold: fn() -> bool,
    ) -> Self {
        Self {
            tap: Tap::new(
                deliver,
                lost,
                Flags::default(),
                Box::new(|| true),
                checking_hold,
            ),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn secure_deadline_for_test(&self, at: Instant) -> Option<Instant> {
        self.tap
            .dispatch(Raw::Deadline, None, at, || true, || unreachable!());
        self.tap.deadline.get()
    }

    /// One keyboard event as the tap hands it over: `keycode`'s modifier change leaving `flags`,
    /// or with no keycode the deadline, whose fresh read gives `flags`. Returns the next deadline.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hear_for_test(&self, keycode: Option<u16>, flags: u64, at: Instant) -> Option<Instant> {
        let raw = keycode.map_or(Raw::Deadline, |keycode| Raw::FlagsChanged {
            keycode,
            flags: Flags(flags),
            posted: false,
        });
        let stamp = keycode.map(|_| 2);
        (self.tap).dispatch(raw, stamp, at, || false, || Flags(flags));
        self.tap.deadline.get()
    }

    fn make(
        deliver: Deliver,
        lost: Box<dyn Fn(KeysRefused)>,
        mtm: MainThreadMarker,
        checking_hold: fn() -> bool,
    ) -> Result<Self, KeysRefused> {
        let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
        let keys = Self {
            tap: Tap::new(
                deliver,
                lost,
                Flags(flags.0),
                Box::new(granted),
                checking_hold,
            ),
        };
        let info = Rc::as_ptr(&keys.tap).cast_mut().cast::<c_void>();
        // SAFETY: `heard` reads `info` as the `Tap`, which outlives the port: teardown
        // invalidates the port before the `Rc` can drop.
        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                LISTENED,
                Some(heard),
                info,
            )
        };
        let port = port.ok_or(KeysRefused::Tap)?;
        let kept = keys.tap.port.get_or_init(|| Box::new(port.clone()));
        // A tap revoked between the preflight and its making exists but hears nothing.
        if !kept.enabled() {
            return Err(KeysRefused::Tap);
        }
        let source =
            CFMachPort::new_run_loop_source(None, Some(&port), 0).ok_or(KeysRefused::Tap)?;
        let source = keys.tap.source.get_or_init(|| source);
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info,
            retain: None,
            release: None,
            copyDescription: None,
        };
        // SAFETY: CF copies the context; `fired` reads `info` as the `Tap`, which outlives the
        // timer: teardown invalidates it before the `Rc` can drop.
        let timer =
            unsafe { CFRunLoopTimer::new(None, NEVER, NEVER, 0, 0, Some(fired), &raw mut context) };
        let timer = timer.ok_or(KeysRefused::Tap)?;
        let timer = keys.tap.timer.get_or_init(|| timer);
        let main = CFRunLoop::main().ok_or(KeysRefused::Tap)?;
        // SAFETY: a constant CoreFoundation exports.
        let modes = unsafe { kCFRunLoopCommonModes };
        main.add_source(Some(source), modes);
        main.add_timer(Some(timer), modes);
        keys.tap.observe(mtm);
        MADE.set(Rc::downgrade(&keys.tap));
        Ok(keys)
    }

    /// Ends the gesture with a `Reset`, as a press of the talk Esc does, unless the keys are lost.
    pub fn reset(&self) {
        self.tap.hear(Raw::Lifecycle, None);
    }

    /// A claimed plain Esc, instead of ordinary delivery, while the keys are heard: a focused
    /// attempt or the custom chord hears `Uncertain`, the live deadline is disarmed, and `cancel`
    /// runs with the time it happened. The flags last seen are kept, as a lifecycle event preserves them.
    /// `cancel` runs once even when the keys are already lost, which changes nothing else.
    pub fn on_claimed_plain_escape(&self, cancel: impl FnOnce(Instant)) {
        let at = Instant::now();
        if !self.tap.gone.get() {
            self.tap.deadline.set(None);
            self.tap
                .scoped(|scope| scope.read(Raw::Lifecycle, None, at));
            self.tap.schedule();
        }
        cancel(at);
    }

    /// Whether a focused shortcut editor could read the keys now: they're heard and secure input
    /// is off. Observes nothing.
    #[must_use]
    pub fn can_focus_shortcut(&self) -> bool {
        !self.tap.gone.get() && !secure_input()
    }

    /// Reads the keys for a focused shortcut editor while `front` says its window is key: each
    /// observation goes to `tell`, from `Neutral` once every key is up. A practised `chord`'s keys
    /// may go up or down together. The callback gets no typed text. False, starting nothing, when
    /// the keys can't be read.
    pub fn focus_shortcut(
        &self,
        chord: Option<ShortcutChord>,
        front: impl Fn() -> bool + 'static,
        tell: impl Fn(shortcut::Event, Instant) -> Option<Instant> + 'static,
    ) -> bool {
        if !self.can_focus_shortcut() || !front() {
            return false;
        }
        let (focused, told) = Focused::start(keyboard_ticks(), keyboard_neutral);
        let deadline = told.and_then(|event| tell(event, Instant::now()));
        self.tap.scope.replace(Some(Scope {
            focused: focused.practising(chord),
            front: Box::new(front),
            tell: Box::new(move |event, at| Wants::Keys(tell(event, at.instant))),
            wants: Wants::Keys(deadline),
        }));
        self.tap.schedule();
        true
    }

    /// Reads the keys for the saved custom `chord` from any app until the next reset, telling
    /// `tell` only of its own keys and of what ends its gesture. It starts, and starts over after
    /// any doubt, once every key is up. False, starting nothing, when the keys are lost.
    pub fn listen_shortcut(
        &self,
        chord: ShortcutChord,
        tell: impl Fn(shortcut::Event, EventTime) -> Wants + 'static,
    ) -> bool {
        if self.tap.gone.get() {
            return false;
        }
        let mut scope = Scope {
            focused: Focused::live(chord),
            front: Box::new(|| true),
            tell: Box::new(tell),
            wants: Wants::Neutral,
        };
        scope.rearm(Instant::now());
        self.tap.scope.replace(Some(scope));
        self.tap.schedule();
        true
    }

    /// Ends any focused attempt or custom chord's reading, then the gesture with a `Reset`.
    pub fn reset_shortcut(&self) {
        self.tap.scope.take();
        self.reset();
    }

    /// Whether the keys are heard and every key is up, as the default chord's lease needs.
    #[must_use]
    pub fn shortcut_neutral(&self) -> bool {
        self.can_focus_shortcut() && keyboard_neutral()
    }
}

impl Drop for MacKeys {
    /// Ends the gesture with a `Reset` unless the keys are already lost, then disables and
    /// invalidates the tap, takes its source off the main run loop, invalidates the timer and
    /// removes the observers, in that order; nothing outlives the keys.
    fn drop(&mut self) {
        let tap = &self.tap;
        tap.hear(Raw::Lifecycle, None);
        tap.gone.set(true);
        if let Some(port) = tap.port.get() {
            port.disable();
            port.invalidate();
        }
        if let Some(source) = tap.source.get()
            && let Some(main) = CFRunLoop::main()
        {
            // SAFETY: a constant CoreFoundation exports.
            let modes = unsafe { kCFRunLoopCommonModes };
            main.remove_source(Some(source), modes);
        }
        if let Some(timer) = tap.timer.get() {
            timer.invalidate();
        }
        tap.observers.borrow_mut().clear();
    }
}

impl Tap {
    /// Keys that deliver to `deliver` and tell `lost`, from the keyboard's `flags`, reading the
    /// grant through `granted`, with no tap, timer or observer yet.
    fn new(
        deliver: Deliver,
        lost: Box<dyn Fn(KeysRefused)>,
        flags: Flags,
        granted: Box<dyn Fn() -> bool>,
        checking_hold: fn() -> bool,
    ) -> Rc<Self> {
        Rc::new(Self {
            deliver,
            checking_hold,
            lost,
            granted,
            gone: Cell::new(false),
            prev: Cell::new(flags),
            deadline: Cell::new(None),
            port: OnceCell::new(),
            source: OnceCell::new(),
            timer: OnceCell::new(),
            observers: RefCell::default(),
            scope: RefCell::default(),
        })
    }

    /// Watches sleep and the session resigning, which hide key-ups, and the app becoming active,
    /// when a silently revoked grant or a disabled tap is noticed.
    fn observe(self: &Rc<Self>, mtm: MainThreadMarker) {
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let mut observers = self.observers.borrow_mut();
        // SAFETY: constants AppKit exports.
        let resets = unsafe {
            [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceSessionDidResignActiveNotification,
            ]
        };
        for name in resets {
            let tap = Rc::downgrade(self);
            observers.push(Observer::new(
                &workspace,
                name,
                move |_| with(&tap, |tap| tap.hear(Raw::Lifecycle, None)),
                mtm,
            ));
        }
        let tap = Rc::downgrade(self);
        // SAFETY: a constant AppKit exports.
        let active = unsafe { NSApplicationDidBecomeActiveNotification };
        let center = NSNotificationCenter::defaultCenter();
        observers.push(Observer::new(
            &center,
            active,
            move |_| {
                with(&tap, |tap| {
                    tap.check();
                });
            },
            mtm,
        ));
    }

    /// One event from the tap, whose fields are read only for a kind the tap listens for.
    fn event(&self, kind: CGEventType, event: NonNull<CGEvent>) {
        let mut stamp = None;
        let raw = mac_keys::raw(kind.0, || {
            // SAFETY: a listened kind's event is the tap's, alive for this call.
            let event = unsafe { event.as_ref() };
            stamp = Some(CGEvent::timestamp(Some(event)));
            let field = |field| CGEvent::integer_value_field(Some(event), field);
            (
                field(CGEventField::KeyboardEventKeycode),
                field(CGEventField::KeyboardEventAutorepeat),
                CGEvent::flags(Some(event)).0,
                field(CGEventField::EventSourceStateID),
            )
        });
        if let Some(raw) = raw {
            self.take(raw, stamp);
        }
    }

    /// Hears `raw` as the tap gave it; a disabled tap is enabled again after its `Reset`.
    fn take(&self, raw: Raw, stamp: Option<u64>) {
        self.hear(raw, stamp);
        if raw == Raw::TapDisabled {
            self.enable();
        }
    }

    /// Decodes `raw`, stamped `stamp` in the keyboard clock's nanoseconds when the tap stamped it,
    /// delivers what it means and sets the timer for the deadline delivery returns. Keys lost
    /// meanwhile, even by a delivery, deliver nothing more.
    fn hear(&self, raw: Raw, stamp: Option<u64>) {
        if self.gone.get() {
            return;
        }
        let at = Instant::now();
        self.scoped(|scope| scope.read(raw, stamp, at));
        self.dispatch(raw, stamp, at, secure_input, || {
            Flags(CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).0)
        });
    }

    fn dispatch(
        &self,
        raw: Raw,
        stamp: Option<u64>,
        at: Instant,
        secure: fn() -> bool,
        sample: impl Fn() -> Flags,
    ) {
        let secure = secure();
        let checking = raw == Raw::Deadline && (self.checking_hold)();
        let (events, flags) = mac_keys::TALK.decode(self.prev.get(), raw, secure && !checking);
        self.prev.set(flags);
        let queued = stamp;
        let read: fn(Instant) -> Result<Instant, Refusal> = read_chord;
        let read = stamp.map(|_| read);
        for event in events.into_iter().flatten() {
            if self.gone.get() {
                return;
            }
            // Before the hold's delivery, as on Windows: a watch that delivery starts never hears
            // the event that started it.
            screen_watch::heard(event, mac_keys::TALK.physical(event));
            let mut time = mac_keys::TALK.event_time(event, at, flags, queued, read);
            let sampled = (event == Event::Deadline && !secure).then(&sample);
            time.default_down = sampled.map(|state| mac_keys::TALK.down(state));
            self.deadline.set((self.deliver)(event, time));
            if checking
                && self.deadline.get().is_none()
                && let Some(state) = sampled
            {
                self.prev.set(state);
            }
        }
        // After the deliveries, so a `Reset` among them can't end what the proof just armed.
        self.scoped(|scope| scope.rearm(Instant::now()));
        self.schedule();
    }

    /// Runs `then` on the other reader of the keys, if any. It is put back only while the keys are
    /// heard: telling it may have lost them.
    fn scoped(&self, then: impl FnOnce(&mut Scope)) {
        let Some(mut scope) = self.scope.take() else {
            return;
        };
        then(&mut scope);
        if !self.gone.get() {
            self.scope.replace(Some(scope));
        }
    }

    /// Sets the timer for the next deadline of either reader, or the next grant tick.
    fn schedule(&self) {
        let now = Instant::now();
        let scoped = (self.scope.borrow().as_ref()).and_then(|scope| scope.next_fire(now));
        let date = mac_keys::TALK
            .next_fire(self.deadline.get(), self.prev.get(), now)
            .into_iter()
            .chain(scoped)
            .min()
            .map_or(NEVER, |at| {
                CFAbsoluteTimeGetCurrent() + at.saturating_duration_since(now).as_secs_f64()
            });
        if let Some(timer) = self.timer.get() {
            timer.set_next_fire_date(date);
        }
    }

    /// The timer fired: keys that can't be heard are dealt with; a due deadline is delivered.
    fn fire(&self) {
        if !self.check() {
            return;
        }
        let now = Instant::now();
        self.scoped(|scope| {
            scope.fire(now);
            scope.rearm(now);
        });
        if self.deadline.get().is_some_and(|due| due <= now) {
            self.hear(Raw::Deadline, None);
        } else {
            self.schedule();
        }
    }

    /// Whether the keys can still be heard: a revoked grant loses them, and a tap found disabled
    /// is heard as disabled, so it resets and is enabled again or lost. The tap's state is read
    /// too, in case a revoke doesn't change the grant this process reads.
    fn check(&self) -> bool {
        if !(self.granted)() {
            self.lose(KeysRefused::NotGranted);
        } else if self.port.get().is_some_and(|port| !port.enabled()) {
            self.take(Raw::TapDisabled, None);
        }
        !self.gone.get()
    }

    /// The system disabled the tap, whose `Reset` is already delivered: it's enabled again while
    /// the grant holds.
    fn enable(&self) {
        let Some(port) = self.port.get().filter(|_| !self.gone.get()) else {
            return;
        };
        if !(self.granted)() {
            self.lose(KeysRefused::NotGranted);
            return;
        }
        port.enable();
        if !port.enabled() {
            self.lose(blame(KeysRefused::Disabled, &self.granted));
        }
    }

    /// Ends the gesture with a `Reset` and tells `lost`, once; nothing is delivered after.
    fn lose(&self, why: KeysRefused) {
        self.hear(Raw::Lifecycle, None);
        if !self.gone.replace(true) {
            (self.lost)(why);
        }
    }
}

/// Runs `then` on the keys while they live.
fn with(tap: &Weak<Tap>, then: impl FnOnce(&Tap)) {
    if let Some(tap) = tap.upgrade() {
        then(&tap);
    }
}

/// Runs `make` only with the grant. Without it nothing is made, since a tap made then may itself
/// prompt, or deliver nothing.
fn admit<T>(
    granted: impl FnOnce() -> bool,
    make: impl FnOnce() -> Result<T, KeysRefused>,
) -> Result<T, KeysRefused> {
    if granted() {
        make()
    } else {
        Err(KeysRefused::NotGranted)
    }
}

/// `why` the tap failed after the grant was read, unless the grant is gone now: then a revoke in
/// between is the likelier cause, and only granting it again can help.
fn blame(why: KeysRefused, granted: impl FnOnce() -> bool) -> KeysRefused {
    if granted() {
        why
    } else {
        KeysRefused::NotGranted
    }
}

/// Whether Input Monitoring is granted now, read without prompting.
fn granted() -> bool {
    CGPreflightListenEventAccess()
}

/// Whether secure input is on now, under which the keys typed may be hidden from the tap.
fn secure_input() -> bool {
    // SAFETY: a plain query with no arguments.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// Whether `keycode` is down on the keyboard now.
fn key_down(keycode: u16) -> bool {
    CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, keycode)
}

/// Whether every key is up on the keyboard now.
fn keyboard_neutral() -> bool {
    let flags = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
    mac_focused::neutral(Flags(flags.0), key_down)
}

/// The exact chord read a re-arm runs: the keyboard's own key states and flags.
fn read_chord(_: Instant) -> Result<Instant, Refusal> {
    let state = CGEventSourceStateID::HIDSystemState;
    let flags = Flags(CGEventSource::flags_state(state).0);
    exact(|keycode| CGEventSource::key_state(state, keycode), flags)
}

/// `Chord::exact` as a re-arm reads it: now, or the chord refusal.
fn exact(down: impl FnMut(u16) -> bool, flags: Flags) -> Result<Instant, Refusal> {
    if mac_keys::TALK.exact(down, flags) {
        Ok(Instant::now())
    } else {
        Err(Refusal::Chord)
    }
}

/// The tap's callback, on the main run loop: a listen-only tap's event passes on as it came.
unsafe extern "C-unwind" fn heard(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: `info` is the `Tap` the port was made with, alive until the port is invalidated.
    let tap = unsafe { held(info) };
    tap.event(kind, event);
    event.as_ptr()
}

/// The timer's callback, on the main run loop.
unsafe extern "C-unwind" fn fired(_timer: *mut CFRunLoopTimer, info: *mut c_void) {
    // SAFETY: `info` is the `Tap` the timer was made with, alive until the timer is invalidated.
    let tap = unsafe { held(info) };
    tap.fire();
}

/// The `Tap` a callback's `info` names, held for the call, so a `lost` that drops the keys
/// doesn't free it under the callback.
///
/// # Safety
/// `info` is `Rc::as_ptr` of a live `Tap`.
unsafe fn held(info: *mut c_void) -> Rc<Tap> {
    let tap = info.cast::<Tap>().cast_const();
    // SAFETY: the caller's live `Rc`'s pointer.
    unsafe { Rc::increment_strong_count(tap) };
    // SAFETY: gives back the count just taken.
    unsafe { Rc::from_raw(tap) }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
