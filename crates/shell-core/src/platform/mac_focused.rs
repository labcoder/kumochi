//! A focused shortcut editor's reading of the Mac's key events, and the saved custom chord's from
//! any app, as Windows' Raw Input scope reads its records. Pure, with no system calls, so every
//! system's tests run it: the event tap hands each `Raw` here with what it read of the system as
//! the event arrived. How it fits: docs/development/input.md, "The Mac's focused listener".

use std::time::{Duration, Instant};

use kumochi_protocol::message::ShortcutChord;

use super::mac_keys::{FN, Flags, Raw, SIDED};
use crate::input::shortcut::{Event, Key, Shortcut, Wants};
use crate::input::{Edge, PhysicalKey, TalkHeld};

/// F1 through F20's keycodes, in order.
const FUNCTION: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];
const ESCAPE: u16 = 53;
const FN_KEY: u16 = FN.0;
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

/// Whether keys count yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// Not before every key is proved up.
    #[default]
    AwaitingNeutral,
    Reading,
    Lost,
}

/// One focused attempt: nothing counts before the keys are proved neutral, and anything it can't
/// trust ends it with `Uncertain`, once. The saved chord's reading instead starts over at the next
/// neutral.
#[derive(Debug, Default)]
pub(crate) struct Focused {
    state: State,
    /// The keyboard clock when the attempt started reading: a key stamped at or before it was
    /// pressed for something else.
    origin: u64,
    /// The chord practised or heard; none while one is being set.
    chord: Option<ShortcutChord>,
    /// The chord's function key is down, as its own events say in their order.
    function: bool,
    /// The saved chord's keys down after the last key it was told.
    told: TalkHeld,
    /// Reads the saved chord from any app, rather than for an editor.
    pub(crate) live: bool,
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
            state: if neutral {
                State::Reading
            } else {
                State::AwaitingNeutral
            },
            origin: now,
            ..Self::default()
        };
        (focused, neutral.then_some(Event::Neutral))
    }

    /// The attempt practises `chord`.
    pub(crate) fn practising(self, chord: Option<ShortcutChord>) -> Self {
        Self { chord, ..self }
    }

    /// `chord` heard from any app, which reads from its first [`rearm`](Self::rearm).
    pub(crate) fn live(chord: ShortcutChord) -> Self {
        Self {
            chord: Some(chord),
            live: true,
            ..Self::default()
        }
    }

    /// Neutral for the saved chord, when `neutral` finds the keys so and none may be hidden: only
    /// a key stamped after this proof counts, so none still waiting for the tap does.
    pub(crate) fn rearm(&mut self, seen: Seen, neutral: impl FnOnce() -> bool) -> Option<Event> {
        if seen.secure || !neutral() {
            return None;
        }
        self.state = State::Reading;
        self.function = false;
        self.told = TalkHeld::default();
        self.origin = seen.now;
        Some(Event::Neutral)
    }

    /// What `raw` tells the saved chord, which wants `wants`: another key tells nothing while no
    /// key of the chord is down, and ends the gesture otherwise. A chord key counts however long
    /// it waited for the tap, since the system's own key state bears it out.
    pub(crate) fn hear(
        &mut self,
        raw: Raw,
        seen: Seen,
        wants: Wants,
        down: impl Fn(u16) -> bool,
    ) -> Option<Event> {
        if wants == Wants::Neutral {
            return None;
        }
        if seen.secure {
            return Some(Event::Uncertain);
        }
        let others = keycode(raw).is_some_and(|code| !key(code).is_some_and(|key| self.has(key)));
        if wants == Wants::Chord && others {
            return None;
        }
        match self.meaning(raw, &down) {
            Meaning::Skip => None,
            Meaning::Key(
                event @ Event::Key {
                    id,
                    key,
                    edge,
                    held,
                },
            ) if self.has(key) => {
                let ordered = seen
                    .stamp
                    .is_some_and(|stamp| stamp > self.origin && stamp <= seen.now);
                // No autorepeat is a key here, so one that goes down while told down lost its
                // release: taken for a repeat, its next release would send what was heard between.
                let again = edge == Edge::Down && self.told.0.contains(&Some(id));
                Some(if ordered && self.alone(&down) && !again {
                    self.told = held;
                    event
                } else {
                    Event::Uncertain
                })
            }
            Meaning::Lost => Some(Event::Uncertain),
            Meaning::Key(_) | Meaning::Distrusted => {
                (wants != Wants::Chord).then_some(Event::Uncertain)
            }
        }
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
        if self.state == State::Lost {
            return None;
        }
        let meaning = if !seen.front || seen.secure {
            Meaning::Lost
        } else {
            self.meaning(raw, &down)
        };
        match meaning {
            Meaning::Skip => None,
            Meaning::Lost => Some(self.lose()),
            // Before neutral only the proof counts: Esc held on entry may still go up.
            _ if self.state == State::AwaitingNeutral => {
                self.origin = seen.now;
                neutral().then(|| {
                    self.state = State::Reading;
                    Event::Neutral
                })
            }
            Meaning::Key(event) if self.covers(seen) => Some(event),
            Meaning::Distrusted | Meaning::Key(_) => Some(self.lose()),
        }
    }

    /// A deadline is evidence only while the foreground and exact down set can still be read. It
    /// doesn't pass through the default's gesture. The saved chord's keys may be going up as they
    /// are read, and it is told those still down.
    pub(crate) fn deadline(
        &mut self,
        due: Instant,
        seen: Seen,
        flags: impl FnOnce() -> Flags,
        down: impl Fn(u16) -> bool,
    ) -> Option<Event> {
        if self.state != State::Reading {
            return None;
        }
        if !seen.front || seen.secure {
            return Some(self.lose());
        }
        let flags = flags();
        if flags.0 & FN.1 != 0 && !self.takes_fn() {
            return Some(self.lose());
        }
        let Some(mut held) = held(flags, &down) else {
            return Some(self.lose());
        };
        let expected = |code| PhysicalKey::new(code).is_some_and(|id| held.contains(&Some(id)));
        if !(0..128).all(|code| {
            down(code) == expected(code)
                || (code == FN.0 && self.takes_fn())
                || (self.live && expected(code))
        }) {
            return Some(self.lose());
        }
        if self.live {
            let up = |id: &PhysicalKey| {
                !(0..128).any(|code| down(code) && PhysicalKey::new(code) == Some(*id))
            };
            for key in &mut held {
                key.take_if(|id| up(id));
            }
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
        self.state = State::Lost;
        Event::Uncertain
    }

    fn has(&self, key: Key) -> bool {
        self.chord.is_some_and(|chord| Shortcut::has(chord, key))
    }

    /// Whether fn may stay down beside the chord: a Mac keyboard can need it to send an F-key.
    fn takes_fn(&self) -> bool {
        self.chord.is_some_and(|chord| chord.function().is_some())
    }

    /// Whether every key down now is the chord's.
    fn alone(&self, down: impl Fn(u16) -> bool) -> bool {
        (0..128).filter(|&code| down(code)).all(|code| {
            key(code).is_some_and(|key| self.has(key)) || (code == FN.0 && self.takes_fn())
        })
    }

    /// What `raw` is, with the chord keys down after it. The chord's function key is down as its
    /// own events say, since the keyboard's state may already show the one the tap reads next: a
    /// press still needs the keyboard to bear it out, and a release doesn't.
    fn meaning(&mut self, raw: Raw, down: impl Fn(u16) -> bool) -> Meaning {
        let (keycode, edge, flags) = match raw {
            Raw::TapDisabled | Raw::Lifecycle => return Meaning::Lost,
            Raw::Deadline | Raw::KeyDown { repeat: true, .. } => return Meaning::Skip,
            Raw::FlagsChanged {
                keycode: FN_KEY, ..
            } if self.chord.is_none() || self.takes_fn() => return Meaning::Skip,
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
        let Some(key) = key(keycode) else {
            return Meaning::Distrusted;
        };
        if matches!(key, Key::Function(_)) && self.has(key) {
            self.function = edge == Edge::Down;
        }
        let held = held(flags, |code| {
            if self::key(code).is_some_and(|key| self.has(key)) {
                self.function && (edge == Edge::Up || down(code))
            } else {
                down(code)
            }
        });
        let (Some(id), Some(held)) = (PhysicalKey::new(keycode), held) else {
            return Meaning::Distrusted;
        };
        Meaning::Key(Event::Key {
            id,
            key,
            edge,
            held: TalkHeld(held),
        })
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

/// The key `raw` is about, if it is about one.
fn keycode(raw: Raw) -> Option<u16> {
    match raw {
        Raw::FlagsChanged { keycode, .. }
        | Raw::KeyDown { keycode, .. }
        | Raw::KeyUp { keycode, .. } => Some(keycode),
        Raw::TapDisabled | Raw::Lifecycle | Raw::Deadline => None,
    }
}

/// The key at `keycode`; none for Esc and right Option, which no chord can use.
fn key(keycode: u16) -> Option<Key> {
    match SIDED.iter().find(|&&(code, ..)| code == keycode) {
        Some(&(.., side)) => side.map(Key::Modifier),
        None if keycode == ESCAPE => None,
        None => Some(
            FUNCTION
                .iter()
                .position(|&code| code == keycode)
                .and_then(|n| u8::try_from(n + 1).ok())
                .map_or(Key::Other, Key::Function),
        ),
    }
}

/// The chord keys down now: the sided modifiers `flags` says are down, and the function keys
/// `down` reads; none when more than four are, or right Option is.
fn held(flags: Flags, down: impl Fn(u16) -> bool) -> Option<[Option<PhysicalKey>; 4]> {
    if SIDED
        .iter()
        .any(|&(_, bit, _, side)| side.is_none() && flags.0 & bit != 0)
    {
        return None;
    }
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
