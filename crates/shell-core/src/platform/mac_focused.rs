//! A focused shortcut editor's reading of the Mac's key events, as Windows' Raw Input scope
//! reads its records. Pure, with no system calls, so every system's tests run it: the event tap
//! hands each `Raw` here with what it read of the system as the event arrived. How it fits:
//! docs/development/input.md, "The Mac's focused listener".

use std::time::{Duration, Instant};

use super::mac_keys::{FN, Flags, Raw, SIDED};
use crate::input::shortcut::{Event, Key};
use crate::input::{Edge, PhysicalKey, TalkHeld};

/// F1 through F20's keycodes, in order.
const FUNCTION: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];
const ESCAPE: u16 = 53;
/// How stale a key event may be when the tap reads it, as Windows' focused scope allows.
const COVERAGE: Duration = Duration::from_millis(50);

/// What the tap read of the system as an event arrived.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seen {
    /// The editor's window is still key in the active app.
    pub(crate) front: bool,
    /// Secure input is on, under which keys may be hidden from the tap.
    pub(crate) secure: bool,
    /// The keyboard's stamp on the event, in its clock's nanoseconds, when it has one.
    pub(crate) stamp: Option<u64>,
    /// The keyboard clock as the tap read the event.
    pub(crate) now: u64,
}

/// One focused attempt: nothing counts before the keys are proved neutral, and anything it can't
/// trust ends it with `Uncertain`, once.
#[derive(Debug, Default)]
pub(crate) struct Focused {
    reading: bool,
    lost: bool,
    /// The keyboard clock when the attempt started reading: a key stamped at or before it was
    /// pressed for something else.
    origin: u64,
}

/// What a key event is to the editor before the attempt's state is applied.
enum Meaning {
    /// Nothing: a repeat, or the gesture's deadline.
    Skip,
    /// A key the editor can't take: Esc, right Option or another process's event.
    Distrusted,
    /// The tap stopped seeing every key: disabled, asleep or resigned.
    Lost,
    Key(Event),
}

impl Focused {
    /// An attempt started at keyboard clock `now` that reads keys at once when `neutral` finds
    /// them so, which it tells.
    pub(crate) fn start(now: u64, neutral: impl FnOnce() -> bool) -> (Self, Option<Event>) {
        let neutral = neutral();
        let focused = Self {
            reading: neutral,
            lost: false,
            origin: now,
        };
        (focused, neutral.then_some(Event::Neutral))
    }

    /// What `raw` tells the editor, given `seen`, `neutral`, read only while waiting for it, and
    /// `down`, whether a keycode is down on the keyboard now.
    pub(crate) fn read(
        &mut self,
        raw: Raw,
        seen: Seen,
        neutral: impl FnOnce() -> bool,
        down: impl Fn(u16) -> bool,
    ) -> Option<Event> {
        if self.lost {
            return None;
        }
        let meaning = if !seen.front || seen.secure {
            Meaning::Lost
        } else {
            meaning(raw, down)
        };
        match meaning {
            Meaning::Skip => None,
            Meaning::Lost => Some(self.lose()),
            // Before neutral only the proof counts: Esc held on entry may still go up.
            _ if !self.reading => {
                self.reading = neutral();
                self.origin = seen.now;
                self.reading.then_some(Event::Neutral)
            }
            Meaning::Key(event) if self.covers(seen) => Some(event),
            Meaning::Distrusted | Meaning::Key(_) => Some(self.lose()),
        }
    }

    /// A focused practice deadline is evidence only while the foreground and exact down set
    /// can still be read. It does not pass through the live gesture.
    pub(crate) fn deadline(
        &mut self,
        due: Instant,
        front: bool,
        secure: bool,
        flags: impl FnOnce() -> Flags,
        down: impl Fn(u16) -> bool,
    ) -> Option<Event> {
        if self.lost || !self.reading {
            return None;
        }
        if !front || secure {
            return Some(self.lose());
        }
        let flags = flags();
        if flags.0 & FN.1 != 0
            || SIDED
                .iter()
                .any(|&(_, bit, _, side)| side.is_none() && flags.0 & bit != 0)
        {
            return Some(self.lose());
        }
        let Some(held) = held(flags, &down) else {
            return Some(self.lose());
        };
        if !(0..128).all(|code| {
            down(code) == PhysicalKey::new(code).is_some_and(|id| held.contains(&Some(id)))
        }) {
            return Some(self.lose());
        }
        Some(Event::Deadline {
            due,
            held: TalkHeld(held),
        })
    }

    /// Whether the keyboard stamped the event after the attempt started reading, and at most
    /// `COVERAGE` before the tap read it.
    fn covers(&self, seen: Seen) -> bool {
        seen.stamp.is_some_and(|stamp| {
            stamp > self.origin && age(stamp, seen.now).is_some_and(|age| age <= COVERAGE)
        })
    }

    fn lose(&mut self) -> Event {
        self.lost = true;
        Event::Uncertain
    }
}

/// How long before `now` the keyboard stamped `stamp`; none for a stamp from the future.
pub(crate) fn age(stamp: u64, now: u64) -> Option<Duration> {
    now.checked_sub(stamp).map(Duration::from_nanos)
}

/// Whether no key is down: none of the modifiers a chord or the gesture can see in `flags`, and
/// no key as `down` reads its keycode. Caps Lock's latch isn't a key held.
pub(crate) fn neutral(flags: Flags, mut down: impl FnMut(u16) -> bool) -> bool {
    let held = SIDED.iter().fold(FN.1, |bits, &(_, bit, ..)| bits | bit);
    flags.0 & held == 0 && (0..128).all(|keycode| !down(keycode))
}

fn meaning(raw: Raw, down: impl Fn(u16) -> bool) -> Meaning {
    let (keycode, edge, flags) = match raw {
        Raw::TapDisabled | Raw::Lifecycle => return Meaning::Lost,
        Raw::Deadline | Raw::KeyDown { repeat: true, .. } => return Meaning::Skip,
        Raw::FlagsChanged { posted: true, .. }
        | Raw::KeyDown { posted: true, .. }
        | Raw::KeyUp { posted: true, .. } => return Meaning::Distrusted,
        Raw::FlagsChanged { keycode, flags, .. } => {
            let bit = SIDED.iter().find(|&&(code, ..)| code == keycode);
            let edge = match bit {
                Some(&(_, bit, ..)) if flags.0 & bit == 0 => Edge::Up,
                _ => Edge::Down,
            };
            (keycode, edge, flags)
        }
        Raw::KeyDown { keycode, flags, .. } => (keycode, Edge::Down, flags),
        Raw::KeyUp { keycode, flags, .. } => (keycode, Edge::Up, flags),
    };
    let key = match SIDED.iter().find(|&&(code, ..)| code == keycode) {
        Some(&(.., Some(side))) => Key::Modifier(side),
        Some(&(.., None)) => return Meaning::Distrusted,
        None if keycode == ESCAPE => return Meaning::Distrusted,
        None => FUNCTION
            .iter()
            .position(|&code| code == keycode)
            .and_then(|n| u8::try_from(n + 1).ok())
            .map_or(Key::Other, Key::Function),
    };
    let (Some(id), Some(held)) = (PhysicalKey::new(keycode), held(flags, down)) else {
        return Meaning::Distrusted;
    };
    Meaning::Key(Event::Key {
        id,
        key,
        edge,
        held: TalkHeld(held),
    })
}

/// The chord keys down now: the sided modifiers `flags` says are down, and the function keys
/// `down` reads; none when more than four are.
fn held(flags: Flags, down: impl Fn(u16) -> bool) -> Option<[Option<PhysicalKey>; 4]> {
    let modifiers = SIDED
        .iter()
        .filter(|&&(_, bit, _, side)| side.is_some() && flags.0 & bit != 0)
        .map(|&(code, ..)| code);
    let functions = FUNCTION.iter().copied().filter(|&code| down(code));
    let mut held = [None; 4];
    let mut slots = held.iter_mut();
    for code in modifiers.chain(functions) {
        *slots.next()? = PhysicalKey::new(code);
    }
    Some(held)
}

#[cfg(test)]
#[path = "mac_focused_tests.rs"]
mod tests;
