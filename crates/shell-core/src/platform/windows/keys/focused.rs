//! Focused Raw Input observations. This scope cannot install a global binding.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, HKL, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, VK_CONTROL, VK_F1, VK_F24,
            VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
            VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, KillTimer, RI_KEY_E0, SetTimer,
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
    shortcut::{Event, Key, Modifier},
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
    owner: HWND,
    proxy: HWND,
    layout: HKL,
    origin: Cell<(u64, Instant)>,
    state: Cell<State>,
    deadline: Cell<Option<Instant>>,
    tell: Box<dyn Fn(Event, Instant) -> Option<Instant>>,
}

impl Keys {
    /// Whether the editor can use this listener. This is not a neutral observation.
    #[must_use]
    pub fn can_focus_shortcut(&self, owner: HWND) -> bool {
        self.focused_layout(owner).is_some()
    }

    /// Observe keyboard edges only for an owned, foreground editor. The callback receives no
    /// printable text. Returning false never starts the scope or reports neutral.
    pub fn focus_shortcut(
        &self,
        owner: HWND,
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
            owner,
            proxy,
            layout,
            origin: Cell::new((crate::platform::keyboard_ticks(), Instant::now())),
            state: Cell::new(state),
            deadline: Cell::new(None),
            tell: Box::new(tell),
        });
        self.focused.replace(Some(Rc::clone(&focused)));
        if state == State::Reading {
            focused.observed(Event::Neutral, focused.origin.get().1);
        }
        true
    }

    pub fn reset_shortcut(&self, proxy: HWND) {
        self.focused.take();
        self.mark_coverage_boundary();
        let event = self.physical.borrow_mut().reset();
        self.forward(proxy, event, None, EventTime::new(Instant::now()), None);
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
                    && delegate_escape(&physical.borrow(), self.layout)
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
            let vk = virtual_key(slot, self.layout)?;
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
                    self.observed(Event::Neutral, now);
                }
                return Some(None);
            }
            let queued = queued_keyboard_tick();
            let occurred =
                occurrence(self.origin.get(), queued, crate::platform::keyboard_ticks())?;
            let key = meaning(vk);
            if matches!(key, Key::Function(_)) && raw.VKey != vk {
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
            Some(Some((
                Event::Key {
                    id,
                    key,
                    edge,
                    held: self.proof(held)?,
                },
                occurred,
            )))
        })();
        match event {
            Some(Some((event, occurred))) => self.observed(event, occurred),
            Some(None) => {}
            None => self.lost(now),
        }
    }

    fn proof(&self, held: [Option<(PhysicalKey, u16)>; 4]) -> Option<TalkHeld<4>> {
        let mut expected = [0; 4];
        for (out, (_, slot)) in expected.iter_mut().zip(held.iter().flatten()) {
            *out = virtual_key(*slot, self.layout)?;
        }
        (!expected.contains(&VK_RMENU.0) && exact_async(&expected) && self.foreground_current())
            .then(|| TalkHeld(held.map(|key| key.map(|(id, _)| id))))
    }

    fn fire(&self, physical: &RefCell<Physical>, now: Instant) {
        let Some(due) = self.deadline.get().filter(|&due| due <= now) else {
            return;
        };
        self.disarm();
        let event = (|| {
            if !self.foreground_current() {
                return None;
            }
            let held = physical.borrow().shortcut_held()?;
            Some(Event::Deadline {
                due,
                held: self.proof(held)?,
            })
        })();
        if let Some(event) = event {
            self.observed(event, now);
        } else {
            self.lost(now);
        }
    }

    fn observed(&self, event: Event, at: Instant) {
        let next = (self.tell)(event, at);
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
            let _deadline = (self.tell)(Event::Uncertain, now);
        }
    }

    fn foreground_current(&self) -> bool {
        owned_foreground(self.owner) && foreground_layout() == Some(self.layout)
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
    let down = |key| {
        // SAFETY: a read-only state query for a virtual key on the active desktop.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    };
    std::iter::once(0x03)
        .chain(0x08..=0xFE)
        .filter(|key| ![VK_CONTROL.0, VK_SHIFT.0, VK_MENU.0].contains(key))
        .filter(|key| !(0xC3..=0xDA).contains(key))
        .all(|key| down(key) == expected.contains(&key))
}
