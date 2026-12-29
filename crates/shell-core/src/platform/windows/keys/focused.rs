//! Raw Input observations for a focused shortcut editor, or for the saved custom chord from any
//! window. Neither claims a key: every one still reaches the app in front.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use kumochi_protocol::message::ShortcutChord;
use windows::Win32::{
    Foundation::{HANDLE, HWND},
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, HKL, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, VK_CONTROL, VK_F1, VK_F24,
            VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
            VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, KillTimer, RI_KEY_BREAK, RI_KEY_E0,
            SetTimer,
        },
    },
};

use super::{
    super::{
        physical::Physical,
        raw::{RawKey, foreground_layout},
    },
    Keys, PROXY, queued_keyboard_tick,
};
use crate::input::{
    Edge, Event as Legacy, PhysicalKey, TalkHeld,
    shortcut::{Event, Key, Modifier, Shortcut, Wants},
};
use crate::platform::delivery::EventTime;

pub(super) const PRACTICE_TIMER: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscapeRoute {
    Read,
    WaitForControl,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    AwaitingNeutral,
    Reading,
    WaitingForEscape,
    Lost,
}

fn escape_route(
    state: State,
    slot: u16,
    edge: Edge,
    can_delegate: impl FnOnce() -> bool,
) -> EscapeRoute {
    match (state, slot, edge) {
        (State::WaitingForEscape, 0x1, _) => EscapeRoute::WaitForControl,
        (State::AwaitingNeutral, 0x1, Edge::Down) => {
            if can_delegate() {
                EscapeRoute::Read
            } else {
                EscapeRoute::Cancel
            }
        }
        (State::Reading, 0x1, Edge::Down) if can_delegate() => EscapeRoute::WaitForControl,
        (State::Reading, slot, _) if slot != 0x1 => EscapeRoute::Read,
        (State::AwaitingNeutral, _, _) => EscapeRoute::Read,
        _ => EscapeRoute::Cancel,
    }
}

pub(super) struct Focused {
    /// The editor's window; none for the saved chord, which is heard from any.
    owner: Option<HWND>,
    /// The chord practised or heard; none while one is being set.
    chord: Option<ShortcutChord>,
    proxy: HWND,
    layout: Cell<HKL>,
    origin: Cell<(u64, Instant)>,
    state: Cell<State>,
    wants: Cell<Wants>,
    /// The keys the saved chord was last told are down. A press of one is a repeat and tells
    /// nothing; a press of one the last proof found up is new.
    down: Cell<TalkHeld>,
    deadline: Cell<Option<Instant>>,
    tell: Box<dyn Fn(Event, EventTime) -> Wants>,
}

impl Keys {
    /// Whether the editor can use this listener. This is not a neutral observation.
    #[must_use]
    pub fn can_focus_shortcut(&self, owner: HWND) -> bool {
        self.focused_layout(owner).is_some()
    }

    /// Observe keyboard edges only for an owned, foreground editor. A practised `chord`'s keys may
    /// go up or down together. The callback receives no printable text. Returning false never
    /// starts the scope or reports neutral.
    pub fn focus_shortcut(
        &self,
        owner: HWND,
        chord: Option<ShortcutChord>,
        tell: impl Fn(Event, Instant) -> Option<Instant> + 'static,
    ) -> bool {
        let proxy = PROXY.get();
        if proxy.is_invalid() {
            return false;
        }
        let Some(layout) = self.focused_layout(owner) else {
            return false;
        };
        let state = if self.shortcut_neutral() {
            State::Reading
        } else {
            State::AwaitingNeutral
        };
        let focused = Rc::new(Focused {
            owner: Some(owner),
            chord,
            proxy,
            layout: Cell::new(layout),
            origin: Cell::new((crate::platform::keyboard_ticks(), Instant::now())),
            state: Cell::new(state),
            wants: Cell::new(Wants::Keys(None)),
            down: Cell::default(),
            deadline: Cell::new(None),
            tell: Box::new(move |event, at| Wants::Keys(tell(event, at.instant))),
        });
        self.focused.replace(Some(Rc::clone(&focused)));
        if state == State::Reading {
            focused.observed(Event::Neutral, EventTime::new(focused.origin.get().1));
        }
        true
    }

    /// Hears the saved custom `chord` from any window until the next reset, telling `tell` only of
    /// its own keys and of what ends its gesture. It starts, and starts over after any doubt, once
    /// every key is up. False, starting nothing, when the keys can't be trusted.
    pub fn listen_shortcut(
        &self,
        chord: ShortcutChord,
        tell: impl Fn(Event, EventTime) -> Wants + 'static,
    ) -> bool {
        let proxy = PROXY.get();
        if proxy.is_invalid()
            || !self.watches_desktop()
            || self.deliver.get().is_none()
            || !self.escape_trusted()
        {
            return false;
        }
        let now = Instant::now();
        let listening = Rc::new(Focused {
            owner: None,
            chord: Some(chord),
            proxy,
            layout: Cell::new(HKL::default()),
            origin: Cell::new((crate::platform::keyboard_ticks(), now)),
            state: Cell::new(State::AwaitingNeutral),
            wants: Cell::new(Wants::Neutral),
            down: Cell::default(),
            deadline: Cell::new(None),
            tell: Box::new(tell),
        });
        self.focused.replace(Some(listening));
        self.rearm_shortcut();
        true
    }

    /// Starts the saved chord's reading, or starts it over, once every key is up. Only a key queued
    /// after this proof counts, so none still waiting in the queue does.
    pub(super) fn rearm_shortcut(&self) {
        let Some(listening) = (self.focused_scope())
            .filter(|scope| scope.owner.is_none() && scope.wants.get() == Wants::Neutral)
        else {
            return;
        };
        if let Some(layout) = foreground_layout().filter(|_| self.shortcut_neutral()) {
            listening.layout.set(layout);
            let now = Instant::now();
            listening
                .origin
                .set((crate::platform::keyboard_ticks(), now));
            listening.state.set(State::Reading);
            listening.down.take();
            listening.observed(Event::Neutral, EventTime::new(now));
        }
    }

    pub fn reset_shortcut(&self, proxy: HWND) {
        self.focused.take();
        self.mark_coverage_boundary();
        let event = self.physical.borrow_mut().reset();
        self.forward(proxy, event, None, EventTime::new(Instant::now()));
    }

    /// Advances when native input continuity is lost.
    #[must_use]
    pub fn shortcut_epoch(&self) -> u64 {
        self.shortcut_epoch.get()
    }

    /// The legacy default may resume only after current keyboard state and the raw bank
    /// agree that all participants are up again.
    #[must_use]
    pub fn shortcut_neutral(&self) -> bool {
        let Some(layout) = foreground_layout() else {
            return false;
        };
        // SAFETY: queries only the current foreground window.
        let front = unsafe { GetForegroundWindow() };
        self.watches_desktop()
            && self.escape_trusted()
            && !front.is_invalid()
            && self.physical.borrow().shortcut_held() == Some([None; 4])
            && exact_async(&[])
            // SAFETY: queries only the current foreground window.
            && unsafe { GetForegroundWindow() } == front
            && foreground_layout() == Some(layout)
    }

    pub(super) fn focused_scope(&self) -> Option<Rc<Focused>> {
        self.focused.borrow().clone()
    }

    pub(super) fn focused_lost(&self, now: Instant) {
        if let Some(focused) = self.focused_scope() {
            focused.lost(now);
        }
    }

    pub(super) fn focused_deadline(&self, now: Instant) {
        if let Some(focused) = self.focused_scope() {
            focused.fire(&self.physical, now);
        }
    }

    fn focused_layout(&self, owner: HWND) -> Option<HKL> {
        if !self.watches_desktop()
            || self.deliver.get().is_none()
            || !self.escape_trusted()
            || !owned_foreground(owner)
        {
            return None;
        }
        foreground_layout().filter(|_| owned_foreground(owner))
    }
}

impl Focused {
    pub(super) fn read(
        &self,
        raw: Result<Option<RawKey>, ()>,
        decoded: Option<(Legacy, Option<PhysicalKey>)>,
        physical: &RefCell<Physical>,
        now: Instant,
    ) {
        let state = self.state.get();
        if state == State::Lost || matches!(raw, Ok(None)) {
            return;
        }
        if self.owner.is_none() {
            self.hear(raw, physical, now);
            return;
        }
        let event = (|| {
            let (device, raw) = raw.ok().flatten()?;
            let Some((Legacy::Key { edge, .. }, _)) = decoded else {
                return None;
            };
            if !self.foreground_current() {
                return None;
            }
            let slot = raw.MakeCode | (u16::from(u32::from(raw.Flags) & RI_KEY_E0 != 0) << 8);
            match escape_route(state, slot, edge, || {
                (state == State::AwaitingNeutral
                    || occurrence(
                        self.origin.get(),
                        queued_keyboard_tick(),
                        crate::platform::keyboard_ticks(),
                    )
                    .is_some())
                    && delegate_escape(&physical.borrow(), self.layout.get())
            }) {
                EscapeRoute::WaitForControl => {
                    // The focused control owns plain Escape and returns focus; the raw copy
                    // suspends this attempt without racing that notification.
                    self.state.set(State::WaitingForEscape);
                    self.disarm();
                    return Some(None);
                }
                EscapeRoute::Cancel => return None,
                EscapeRoute::Read => {}
            }
            if slot == 0x138 {
                return None;
            }
            let vk = virtual_key(slot, self.layout.get())?;
            if vk == VK_RMENU.0 || (vk == 0x1B && slot != 0x1) {
                return None;
            }
            if state == State::AwaitingNeutral {
                if physical.borrow().shortcut_held() == Some([None; 4])
                    && exact_async(&[])
                    && self.foreground_current()
                {
                    self.state.set(State::Reading);
                    self.origin.set((crate::platform::keyboard_ticks(), now));
                    self.observed(Event::Neutral, EventTime::new(now));
                }
                return Some(None);
            }
            let queued = queued_keyboard_tick();
            let occurred =
                occurrence(self.origin.get(), queued, crate::platform::keyboard_ticks())?;
            let event = self.edge((device, slot), (vk, raw.VKey), edge, physical)?;
            Some(Some((event, occurred)))
        })();
        match event {
            Some(Some((event, occurred))) => {
                self.observed(event, EventTime::new(now).with_occurrence(occurred));
            }
            Some(None) => {}
            None => self.lost(now),
        }
    }

    /// Reads a key for the saved chord. Another key tells nothing while none of the chord's is
    /// down, so ordinary typing costs no key-state read, and ends the gesture otherwise. A chord
    /// key counts however long it waited in the queue, since a busy UI thread must not end a hold;
    /// its order and the key state still bear it out.
    fn hear(&self, raw: Result<Option<RawKey>, ()>, physical: &RefCell<Physical>, now: Instant) {
        let wants = self.wants.get();
        if wants == Wants::Neutral {
            return;
        }
        let event = (|| {
            let (device, raw) = raw.ok().flatten()?;
            let flags = u32::from(raw.Flags);
            let slot = raw.MakeCode | (u16::from(flags & RI_KEY_E0 != 0) << 8);
            let vk = virtual_key(slot, self.layout.get());
            let Some(vk) = vk.filter(|&vk| self.has(vk)) else {
                return (wants == Wants::Chord).then_some(None);
            };
            let edge = if flags & RI_KEY_BREAK == 0 {
                Edge::Down
            } else {
                Edge::Up
            };
            let queued = queued_keyboard_tick();
            let (after, origin) = self.origin.get();
            if queued <= after {
                return None;
            }
            let id = physical.borrow().shortcut_key(device, slot)?;
            if edge == Edge::Down && self.down.get().0.contains(&Some(id)) {
                return Some(None);
            }
            let event = self.edge((device, slot), (vk, raw.VKey), edge, physical)?;
            let occurred = origin.checked_add(Duration::from_millis(queued - after))?;
            Some(Some((event, queued, occurred)))
        })();
        match event {
            Some(Some((event, queued, occurred))) => self.tell_queued(event, queued, occurred, now),
            Some(None) => {}
            None => self.lost(now),
        }
    }

    fn tell_queued(&self, event: Event, queued: u64, occurred: Instant, now: Instant) {
        let mut at = EventTime::new(now).with_occurrence(occurred);
        at.queued_press = Some(queued);
        at.layout = Some(self.layout.get().into());
        self.observed(event, at);
    }

    /// The checked `edge` of the key at `slot` on `device`, which the layout names `vk` and the
    /// record `named`.
    fn edge(
        &self,
        (device, slot): (HANDLE, u16),
        (vk, named): (u16, u16),
        edge: Edge,
        physical: &RefCell<Physical>,
    ) -> Option<Event> {
        let key = meaning(vk);
        if matches!(key, Key::Function(_)) && named != vk {
            return None;
        }
        let (id, held) = {
            let physical = physical.borrow();
            (
                physical.shortcut_key(device, slot)?,
                physical.shortcut_held()?,
            )
        };
        if (edge == Edge::Down) != held.iter().flatten().any(|&(owner, _)| owner == id) {
            return None;
        }
        let held = self.proof(held, |key, expected, down| {
            borne_out(edge, self.has(key), expected, down)
        })?;
        Some(Event::Key {
            id,
            key,
            edge,
            held,
        })
    }

    /// The keys the records say are down, if the key state now bears each one out.
    fn proof(
        &self,
        held: [Option<(PhysicalKey, u16)>; 4],
        agrees: impl Fn(u16, bool, bool) -> bool,
    ) -> Option<TalkHeld> {
        let mut expected = [0; 4];
        for (out, (_, slot)) in expected.iter_mut().zip(held.iter().flatten()) {
            *out = virtual_key(*slot, self.layout.get())?;
        }
        (!expected.contains(&VK_RMENU.0)
            && sweep(|key, down| agrees(key, expected.contains(&key), down))
            && self.foreground_current())
        .then(|| TalkHeld(held.map(|key| key.map(|(id, _)| id))))
    }

    fn has(&self, vk: u16) -> bool {
        self.chord
            .is_some_and(|chord| Shortcut::has(chord, meaning(vk)))
    }

    fn fire(&self, physical: &RefCell<Physical>, now: Instant) {
        let Some(due) = self.deadline.get().filter(|&due| due <= now) else {
            return;
        };
        self.disarm();
        self.check(physical, now, || {
            if !self.foreground_current() {
                return None;
            }
            let mut held = physical.borrow().shortcut_held()?;
            // The saved chord is told which of its keys are still down, since a release may still
            // be queued; an editor needs every one.
            let live = self.owner.is_none();
            if live {
                for key in &mut held {
                    if let Some((_, slot)) = *key
                        && !async_down(virtual_key(slot, self.layout.get())?)
                    {
                        *key = None;
                    }
                }
            }
            let held = self.proof(held, |_, expected, down| {
                expected == down || (live && expected)
            })?;
            Some(Event::Deadline { due, held })
        });
    }

    fn check(&self, raw: &RefCell<Physical>, now: Instant, read: impl FnOnce() -> Option<Event>) {
        let revision = raw.borrow().revision;
        if let Some(event) = read() {
            self.observed(event, EventTime::new(now));
            if self.owner.is_none()
                && self.wants.get() == Wants::Neutral
                && let Event::Deadline { held, .. } = event
            {
                raw.borrow_mut().forget_released(revision, |id, slot| {
                    !held.0.contains(&Some(id))
                        && virtual_key(slot, self.layout.get()).is_some_and(|vk| self.has(vk))
                });
            }
        } else {
            self.lost(now);
        }
    }

    fn observed(&self, event: Event, at: EventTime) {
        if let Event::Key { held, .. } | Event::Deadline { held, .. } = event {
            self.down.set(held);
        }
        let wants = (self.tell)(event, at);
        self.wants.set(wants);
        let next = match wants {
            Wants::Keys(next) => next,
            Wants::Neutral | Wants::Chord => None,
        };
        if self.deadline.get() == next {
            return;
        }
        self.disarm();
        if let Some(due) = next {
            let millis = due
                .saturating_duration_since(Instant::now())
                .as_micros()
                .div_ceil(1000);
            let millis = u32::try_from(millis).unwrap_or(u32::MAX).max(1);
            // SAFETY: the armed listener's proxy belongs to this thread.
            if unsafe { SetTimer(Some(self.proxy), PRACTICE_TIMER, millis, None) } == 0 {
                self.lost(Instant::now());
            } else {
                self.deadline.set(Some(due));
            }
        }
    }

    fn disarm(&self) {
        if self.deadline.take().is_some() {
            // SAFETY: this scope armed the timer on the proxy on this thread.
            if let Err(error) = unsafe { KillTimer(Some(self.proxy), PRACTICE_TIMER) } {
                tracing::debug!(%error, "the focused shortcut deadline was already gone");
            }
        }
    }

    fn lost(&self, now: Instant) {
        self.disarm();
        if self.state.replace(State::Lost) != State::Lost {
            self.wants
                .set((self.tell)(Event::Uncertain, EventTime::new(now)));
        }
    }

    fn foreground_current(&self) -> bool {
        self.owner.is_none_or(owned_foreground) && foreground_layout() == Some(self.layout.get())
    }
}

impl Drop for Focused {
    fn drop(&mut self) {
        self.disarm();
    }
}

fn occurrence((after, origin): (u64, Instant), queued: u64, tick: u64) -> Option<Instant> {
    let age = tick.checked_sub(queued)?;
    if queued <= after || age > 50 {
        return None;
    }
    origin.checked_add(Duration::from_millis(queued - after))
}

fn delegate_escape(physical: &Physical, layout: HKL) -> bool {
    physical.shortcut_held().is_some_and(|held| {
        held.iter().flatten().all(|&(_, scan)| scan == 0x1)
            && foreground_layout() == Some(layout)
            && (exact_async(&[0x1B]) || exact_async(&[]))
    })
}

#[cfg(test)]
#[test]
fn plain_escape_suspends_without_racing_the_control_and_modified_escape_cancels() {
    assert_eq!(
        escape_route(State::Reading, 0x1, Edge::Down, || true),
        EscapeRoute::WaitForControl
    );
    assert_eq!(
        escape_route(State::WaitingForEscape, 0x1, Edge::Up, || false),
        EscapeRoute::WaitForControl
    );
    assert_eq!(
        escape_route(State::WaitingForEscape, 0x1D, Edge::Down, || false),
        EscapeRoute::Cancel
    );
    assert_eq!(
        escape_route(State::Reading, 0x1, Edge::Down, || false),
        EscapeRoute::Cancel
    );
    assert_eq!(
        escape_route(State::Reading, 0x1D, Edge::Down, || false),
        EscapeRoute::Read
    );
    assert_eq!(
        escape_route(State::Lost, 0x1, Edge::Down, || true),
        EscapeRoute::Cancel
    );
}

#[cfg(test)]
#[test]
fn escape_held_before_entry_does_not_wait_for_a_key_down_the_control_never_saw() {
    assert_eq!(
        escape_route(State::AwaitingNeutral, 0x1, Edge::Up, || true),
        EscapeRoute::Read
    );
    assert_eq!(
        escape_route(State::AwaitingNeutral, 0x1, Edge::Down, || true),
        EscapeRoute::Read
    );
    assert_eq!(
        escape_route(State::Reading, 0x1, Edge::Up, || true),
        EscapeRoute::Cancel
    );
}

/// With two keys pressed or released together the key state already shows both, so a press may find
/// another chord key down early and a release may find any chord key either way; a key outside the
/// chord must match its record. Mutations: match exactly; let a press find a chord key up early;
/// let another key differ.
#[cfg(test)]
#[test]
fn a_key_state_may_run_ahead_of_the_records_only_for_the_chord() {
    for (edge, chord, expected, down, agrees) in [
        (Edge::Down, true, true, true, true),
        (Edge::Down, true, false, true, true),
        (Edge::Down, true, true, false, false),
        (Edge::Up, true, true, false, true),
        (Edge::Up, true, false, true, true),
        (Edge::Down, false, false, true, false),
        (Edge::Up, false, true, false, false),
        (Edge::Up, false, false, false, true),
    ] {
        assert_eq!(
            borne_out(edge, chord, expected, down),
            agrees,
            "{edge:?} {chord} {expected} {down}"
        );
    }
}

#[cfg(test)]
#[test]
fn queued_shortcut_keeps_occurrence_time_or_refuses_stale_input() {
    let now = Instant::now();
    assert_eq!(
        occurrence((100, now), 150, 200),
        now.checked_add(Duration::from_millis(50))
    );
    assert_eq!(occurrence((100, now), 149, 200), None);
    assert_eq!(occurrence((150, now), 150, 200), None);
    assert_eq!(occurrence((100, now), 201, 200), None);
    let made = occurrence((100, now), 150, 182).unwrap();
    let broke = occurrence((100, now), 430, 430).unwrap();
    assert_eq!(broke.duration_since(made), Duration::from_millis(280));
}

#[cfg(test)]
#[test]
fn a_cancelled_saved_check_forgets_only_its_own_keys_still_seen_up() {
    let now = Instant::now();
    let keyboard = HANDLE(std::ptr::without_provenance_mut(1));
    let physical = RefCell::new(Physical::default());
    let record = |slot, edge| {
        let key = crate::input::Key::Other(PhysicalKey::new(slot).unwrap());
        let mut raw = physical.borrow_mut();
        raw.key(keyboard, slot, Legacy::Key { key, edge }, None, None);
        raw.shortcut_key(keyboard, slot)
    };
    let [ctrl, alt, shift] = [0x11D, 0x38, 0x2A].map(|slot| record(slot, Edge::Down));
    let mut focused = Focused {
        owner: None,
        chord: Some(ShortcutChord::new(0b110, None).unwrap()),
        proxy: HWND::default(),
        layout: Cell::default(),
        origin: Cell::new((0, now)),
        state: Cell::new(State::Reading),
        wants: Cell::new(Wants::Keys(None)),
        down: Cell::default(),
        deadline: Cell::new(None),
        tell: Box::new(|_, _| Wants::Keys(None)),
    };
    let held = || {
        physical
            .borrow()
            .shortcut_held()
            .unwrap()
            .map(|k| k.map(|(id, _)| id))
    };
    let all = [shift, alt, ctrl, None];
    let proof = || {
        Some(Event::Deadline {
            due: now,
            held: TalkHeld([alt, None, None, None]),
        })
    };
    focused.check(&physical, now, proof);
    assert_eq!(held(), all, "still waiting for a queued release");
    focused.tell = Box::new(|_, _| Wants::Neutral);
    focused.check(&physical, now, || {
        let event = proof();
        record(0x11D, Edge::Down);
        event
    });
    assert_eq!(held(), all, "a newer down wins");
    focused.check(&physical, now, proof);
    assert_eq!(held(), [shift, alt, None, None]);
    record(0x2A, Edge::Up);
    record(0x38, Edge::Up);
    assert_eq!(held(), [None; 4], "ready for the very next chord");
    record(0x11D, Edge::Down);
    focused.check(&physical, now, || None);
    assert_eq!(held(), [ctrl, None, None, None], "no proof");
}

#[cfg(test)]
fn saved_chord(start: Instant, tell: impl Fn(Event, EventTime) -> Wants + 'static) -> Focused {
    Focused {
        owner: None,
        chord: Some(ShortcutChord::new(1, Some(6)).unwrap()),
        proxy: HWND::default(),
        layout: Cell::default(),
        origin: Cell::new((0, start)),
        state: Cell::new(State::Reading),
        wants: Cell::new(Wants::Keys(None)),
        down: Cell::default(),
        deadline: Cell::new(None),
        tell: Box::new(tell),
    }
}

#[cfg(test)]
#[test]
fn a_queued_release_keeps_both_the_gesture_time_and_the_handler_time() {
    let start = Instant::now();
    let told = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&told);
    let focused = saved_chord(start, move |event, at| {
        log.borrow_mut().push((event, at.instant, at.heard_at));
        Wants::Keys(None)
    });
    let release = Event::Key {
        id: PhysicalKey::new(0x40).unwrap(),
        key: Key::Function(6),
        edge: Edge::Up,
        held: TalkHeld::default(),
    };
    let occurred = start + Duration::from_millis(10);
    let heard = start + Duration::from_millis(30);
    focused.tell_queued(release, 10, occurred, heard);
    assert_eq!(told.take(), [(release, occurred, heard)]);
}

/// A press of a key the last proof still found down is a repeat. One of a key it found up is told,
/// though the records never saw the release, so a lost release can't hide a new press. No key is
/// really down here, so that press can't be borne out. Mutations: compare with the records; forget
/// what the proof found; tell a repeat.
#[cfg(test)]
#[test]
fn a_press_of_a_key_the_last_proof_found_up_is_not_a_repeat() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::{
        Input::{KeyboardAndMouse::GetKeyboardLayout, RAWKEYBOARD},
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, PostMessageW, WM_APP},
    };

    let window = super::tests::TestWindow::new();
    let mut message = MSG::default();
    // SAFETY: posts to the test's own live window.
    unsafe { PostMessageW(Some(window.0), WM_APP, WPARAM(0), LPARAM(0)) }.expect("posted");
    // SAFETY: reads that message back, which gives this thread a message time.
    let read = unsafe { PeekMessageW(&raw mut message, Some(window.0), WM_APP, WM_APP, PM_REMOVE) };
    assert!(read.as_bool());
    let told = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&told);
    let now = Instant::now();
    let mut focused = saved_chord(now, move |event, _| {
        log.borrow_mut().push(event);
        Wants::Keys(None)
    });
    focused.proxy = window.0;
    // SAFETY: reads this thread's own layout.
    focused.layout.set(unsafe { GetKeyboardLayout(0) });
    let keyboard = HANDLE(std::ptr::without_provenance_mut(1));
    let physical = RefCell::new(Physical::default());
    let [ctrl, f6] = [0x1D, 0x40].map(|slot| {
        let key = crate::input::Key::Other(PhysicalKey::new(slot).unwrap());
        let edge = Edge::Down;
        let mut physical = physical.borrow_mut();
        physical.key(keyboard, slot, Legacy::Key { key, edge }, None, None);
        physical.shortcut_key(keyboard, slot)
    });
    let proof = |keys| Event::Deadline {
        due: now,
        held: TalkHeld(keys),
    };
    let press = |slot, vk: u16| {
        let raw = RAWKEYBOARD {
            MakeCode: slot,
            VKey: vk,
            ..Default::default()
        };
        focused.hear(Ok(Some((keyboard, raw))), &physical, now);
        told.take()
    };
    let f6_vk = VK_F1.0 + 5;

    focused.observed(proof([ctrl, f6, None, None]), EventTime::new(now));
    told.take();
    assert_eq!(press(0x40, f6_vk), [], "a repeat");

    focused.observed(proof([ctrl, None, None, None]), EventTime::new(now));
    told.take();
    assert_eq!(press(0x1D, VK_CONTROL.0), [], "still a repeat");
    assert_eq!(press(0x40, f6_vk), [Event::Uncertain], "a new press");
}

fn owned_foreground(owner: HWND) -> bool {
    // SAFETY: queries only the current foreground window.
    let foreground = unsafe { GetForegroundWindow() };
    if owner.is_invalid() || foreground != owner {
        return false;
    }
    let mut pid = 0;
    // SAFETY: the output integer is writable; an invalid window returns no thread.
    let thread = unsafe { GetWindowThreadProcessId(owner, Some(&raw mut pid)) };
    // SAFETY: no input or output pointers.
    thread != 0 && pid == unsafe { GetCurrentProcessId() }
}

fn virtual_key(slot: u16, layout: HKL) -> Option<u16> {
    let side = match slot {
        0x01D => Some(VK_LCONTROL),
        0x11D => Some(VK_RCONTROL),
        0x038 => Some(VK_LMENU),
        0x138 => Some(VK_RMENU),
        0x02A => Some(VK_LSHIFT),
        0x036 => Some(VK_RSHIFT),
        0x15B => Some(VK_LWIN),
        0x15C => Some(VK_RWIN),
        _ => None,
    };
    if let Some(side) = side {
        return Some(side.0);
    }
    let scan = if slot & 0x100 == 0 {
        slot
    } else {
        0xE000 | (slot & 0xFF)
    };
    // SAFETY: pure layout lookup, with the foreground layout bracketed by the caller.
    let vk = unsafe { MapVirtualKeyExW(u32::from(scan), MAPVK_VSC_TO_VK_EX, Some(layout)) };
    u16::try_from(vk).ok().filter(|&key| key != 0)
}

fn meaning(vk: u16) -> Key {
    let modifier = match vk {
        vk if vk == VK_LCONTROL.0 => Modifier::LeftControl,
        vk if vk == VK_RCONTROL.0 => Modifier::RightControl,
        vk if vk == VK_LMENU.0 => Modifier::LeftAlt,
        vk if vk == VK_LSHIFT.0 => Modifier::LeftShift,
        vk if vk == VK_RSHIFT.0 => Modifier::RightShift,
        vk if vk == VK_LWIN.0 => Modifier::LeftWin,
        vk if vk == VK_RWIN.0 => Modifier::RightWin,
        vk if (VK_F1.0..=VK_F24.0).contains(&vk) => {
            return Key::Function(u8::try_from(vk - VK_F1.0 + 1).expect("F1 through F24"));
        }
        _ => return Key::Other,
    };
    Key::Modifier(modifier)
}

fn exact_async(expected: &[u16]) -> bool {
    sweep(|key, down| down == expected.contains(&key))
}

/// Whether a key's state now, `down`, agrees with an `edge`'s records, which say `expected`. The
/// state can be a moment ahead of the records: with two keys pressed or released together, it
/// already shows the second. So a press allows another chord key to be down early, a release any
/// chord key, and every key outside the chord must match.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "what the records and the key state say of one key, and whether it is the chord's"
)]
fn borne_out(edge: Edge, chord: bool, expected: bool, down: bool) -> bool {
    expected == down || (chord && (edge == Edge::Up || down))
}

/// Whether `agrees` holds for every key and its state now. The generic Ctrl, Shift and Alt codes
/// and the gamepad range don't count.
fn sweep(agrees: impl Fn(u16, bool) -> bool) -> bool {
    std::iter::once(0x03)
        .chain(0x08..=0xFE)
        .filter(|key| ![VK_CONTROL.0, VK_SHIFT.0, VK_MENU.0].contains(key))
        .filter(|key| !(0xC3..=0xDA).contains(key))
        .all(|key| agrees(key, async_down(key)))
}

pub(super) fn async_down(key: u16) -> bool {
    // SAFETY: a read-only state query for a virtual key on the active desktop.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}
