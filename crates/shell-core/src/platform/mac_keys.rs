//! The Mac's key events as the shared gesture reads them. Pure, with no system calls, so every
//! system's tests run it: the Mac's event tap hands each event here with the flags it last saw
//! and whether secure input is on. How it fits: docs/development/input.md, "The Mac's key events".

use std::time::{Duration, Instant};

use crate::input::{Edge, Event, Key, PhysicalKey, TalkHeld};
use crate::platform::delivery::{EventTime, Refusal};

/// The device-dependent modifier word a Mac key event carries (`CGEventFlags`).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Flags(pub(crate) u64);

// Shows no modifiers: which keys are down is typing.
impl std::fmt::Debug for Flags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Flags(..)")
    }
}

/// `NX_DEVICELCTLKEYMASK` and `NX_DEVICELALTKEYMASK`: the chord's two keys.
const LEFT_CONTROL: u64 = 0x1;
const LEFT_OPTION: u64 = 0x20;
const CHORD: u64 = LEFT_CONTROL | LEFT_OPTION;
/// Left Control's and left Option's keycodes, whose edges come from the flags alone.
const CHORD_KEYS: [u16; 2] = [59, 58];
const ESCAPE: u16 = 53;
/// Where a posted key's slot starts, so another process's events never share a key's slot with
/// the keyboard's, as Windows banks each keyboard.
const POSTED_BANK: u16 = 512;
/// How often a hold whose keys are down checks the grant is still there: a revoke may come with
/// no event, and the keys' release would then never be seen.
// shortcut: the tick bounds a revoked hold at a quarter second; drop it if Apple documents a
// revoke notification.
const TICK: Duration = Duration::from_millis(250);

/// The `CGEventType`s the tap hears: the two it is disabled by, and the three it listens for.
const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
/// `kCGEventSourceStateHIDSystemState`: the keyboard's own events.
const HID_SYSTEM_STATE: i64 = 1;

/// Every other sided modifier and fn, with its bit: each cancels the chord as another key does.
const OTHER_MODIFIERS: [(u16, u64); 7] = [
    (62, 0x2000),    // right Control
    (61, 0x40),      // right Option
    (56, 0x2),       // left Shift
    (60, 0x4),       // right Shift
    (55, 0x8),       // left Command
    (54, 0x10),      // right Command
    (63, 0x80_0000), // fn
];

/// What the event tap hands over. `posted` marks an event another process posted rather than the
/// keyboard: the tap is to set it when the event's `kCGEventSourceStateID` isn't the HID system
/// state's. Posted events (a clipboard manager's Cmd+V, dictation) are reported by other apps to
/// carry no device-dependent bits; unverified here.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Raw {
    FlagsChanged {
        keycode: u16,
        flags: Flags,
        posted: bool,
    },
    KeyDown {
        keycode: u16,
        repeat: bool,
        flags: Flags,
        posted: bool,
    },
    KeyUp {
        keycode: u16,
        flags: Flags,
        posted: bool,
    },
    /// The system disabled the tap, by timeout or by user input.
    TapDisabled,
    /// Sleep, or the session resigning.
    Lifecycle,
    /// The gesture's one-shot deadline.
    Deadline,
}

// Shows only the kind: a keycode and its flags are typing.
impl std::fmt::Debug for Raw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::FlagsChanged { .. } => "FlagsChanged(..)",
            Self::KeyDown { .. } => "KeyDown(..)",
            Self::KeyUp { .. } => "KeyUp(..)",
            Self::TapDisabled => "TapDisabled",
            Self::Lifecycle => "Lifecycle",
            Self::Deadline => "Deadline",
        })
    }
}

/// The gesture events `raw` means, in order, given the flags last seen and whether secure input is
/// on now, and the flags to keep for the next event. The chord's edges are the flags' change, so
/// any keyboard event repairs a missed one. A posted event's flags say nothing of the keyboard's
/// modifiers, so it keeps the flags last seen and gives only its own key's edges. While secure
/// input is on, the keys typed may be hidden and can't cancel the chord, so its edges and the
/// deadline become `Reset`.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether secure input is on, as the tap reads it for each event"
)]
pub(crate) fn decode(prev: Flags, raw: Raw, secure: bool) -> ([Option<Event>; 4], Flags) {
    let (flags, posted, keys) = match raw {
        Raw::TapDisabled | Raw::Lifecycle => return (only(Event::Reset), prev),
        Raw::Deadline if secure => return (only(Event::Reset), prev),
        Raw::Deadline => return (only(Event::Deadline), prev),
        Raw::FlagsChanged {
            keycode,
            flags,
            posted,
        } => (flags, posted, modifier(keycode, (!posted).then_some(flags))),
        Raw::KeyDown {
            repeat: true,
            flags,
            posted,
            ..
        } => (flags, posted, [None; 2]),
        Raw::KeyDown {
            keycode,
            flags,
            posted,
            ..
        } => (flags, posted, [key(keycode, Edge::Down, posted), None]),
        Raw::KeyUp {
            keycode,
            flags,
            posted,
        } => (flags, posted, [key(keycode, Edge::Up, posted), None]),
    };
    let flags = if posted { prev } else { flags };
    let chord = [
        (LEFT_CONTROL, Key::LeftControl),
        (LEFT_OPTION, Key::LeftAlt),
    ]
    .map(|(bit, key)| {
        ((prev.0 ^ flags.0) & bit != 0).then_some(Event::Key {
            key,
            edge: if flags.0 & bit == 0 {
                Edge::Up
            } else {
                Edge::Down
            },
        })
    });
    let chord = if secure && chord.iter().any(Option::is_some) {
        [Some(Event::Reset), None]
    } else {
        chord
    };
    let mut events = [None; 4];
    for (slot, event) in events
        .iter_mut()
        .zip(chord.into_iter().chain(keys).flatten())
    {
        *slot = Some(event);
    }
    (events, flags)
}

/// Whether exactly the chord is down: left Control and left Option in `flags`, no other modifier
/// there, and no other key down as `down` reads a keycode's state.
pub(crate) fn exact_chord(mut down: impl FnMut(u16) -> bool, flags: Flags) -> bool {
    let modifiers = OTHER_MODIFIERS
        .iter()
        .fold(CHORD, |modifiers, &(_, bit)| modifiers | bit);
    flags.0 & modifiers == CHORD
        && (0..128)
            .filter(|keycode| !CHORD_KEYS.contains(keycode))
            .all(|keycode| !down(keycode))
}

fn only(event: Event) -> [Option<Event>; 4] {
    [Some(event), None, None, None]
}

/// A modifier's own edge, read from the keyboard's `flags`. The chord's come from the flags
/// instead. Caps Lock, any modifier with no bit of its own, and any posted one, whose flags carry
/// no side bits, report only a toggle, so they go down and up at once.
fn modifier(keycode: u16, flags: Option<Flags>) -> [Option<Event>; 2] {
    if CHORD_KEYS.contains(&keycode) {
        return [None; 2];
    }
    let bit = OTHER_MODIFIERS
        .iter()
        .find(|&&(code, _)| code == keycode)
        .map(|&(_, bit)| bit);
    match bit.zip(flags) {
        Some((bit, flags)) if flags.0 & bit == 0 => [key(keycode, Edge::Up, false), None],
        Some(_) => [key(keycode, Edge::Down, false), None],
        None => {
            let posted = flags.is_none();
            [
                key(keycode, Edge::Down, posted),
                key(keycode, Edge::Up, posted),
            ]
        }
    }
}

/// A key's edge in its bank: the keyboard's, or the posted one past it. Esc stays Esc in either.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the event was posted, as `Raw` says"
)]
fn key(keycode: u16, edge: Edge, posted: bool) -> Option<Event> {
    let bank = if posted { POSTED_BANK } else { 0 };
    let slot = PhysicalKey::new(keycode.checked_add(bank)?)?;
    let key = if keycode == ESCAPE {
        Key::Escape(slot)
    } else {
        Key::Other(slot)
    };
    Some(Event::Key { key, edge })
}

/// What the tap's event of `kind` is; none for a kind the tap doesn't listen for. Only a listened
/// kind's event is read, through `fields`: its keycode, autorepeat, flags and source state. An
/// event whose source isn't the HID system's was posted by another process.
pub(crate) fn raw(kind: u32, fields: impl FnOnce() -> (i64, i64, u64, i64)) -> Option<Raw> {
    if matches!(kind, DISABLED_BY_TIMEOUT | DISABLED_BY_USER_INPUT) {
        return Some(Raw::TapDisabled);
    }
    if !matches!(kind, KEY_DOWN | KEY_UP | FLAGS_CHANGED) {
        return None;
    }
    let (keycode, autorepeat, flags, source) = fields();
    let keycode = u16::try_from(keycode).ok()?;
    let (flags, posted) = (Flags(flags), source != HID_SYSTEM_STATE);
    match kind {
        KEY_DOWN => Some(Raw::KeyDown {
            keycode,
            repeat: autorepeat != 0,
            flags,
            posted,
        }),
        KEY_UP => Some(Raw::KeyUp {
            keycode,
            flags,
            posted,
        }),
        FLAGS_CHANGED => Some(Raw::FlagsChanged {
            keycode,
            flags,
            posted,
        }),
        _ => None,
    }
}

/// When the tap's timer fires next: at the gesture's deadline, and while a chord key is down in
/// `flags`, at the next grant tick if that comes first. At rest, never.
pub(crate) fn next_fire(deadline: Option<Instant>, flags: Flags, now: Instant) -> Option<Instant> {
    let tick = (flags.0 & CHORD != 0).then(|| now + TICK);
    match (deadline, tick) {
        (Some(deadline), Some(tick)) => Some(deadline.min(tick)),
        (deadline, tick) => deadline.or(tick),
    }
}

/// One decoded `event`'s timing, as the tap heard it at `at` with `flags` after it. A chord key's
/// press carries `queued`, the keyboard tick its event was stamped with, and a keyboard event
/// carries `read`, the exact chord read a re-arm runs. A chord key's release says which chord keys
/// are still down.
pub(crate) fn event_time(
    event: Event,
    at: Instant,
    flags: Flags,
    queued: Option<u64>,
    read: Option<fn(Instant) -> Result<Instant, Refusal>>,
) -> EventTime {
    let mut time = EventTime::new(at);
    time.read_chord = read;
    match event {
        Event::Key {
            key: Key::LeftControl | Key::LeftAlt,
            edge: Edge::Down,
        } => time.queued_press = queued,
        Event::Key {
            key: Key::LeftControl | Key::LeftAlt,
            edge: Edge::Up,
        } => {
            time.held = TalkHeld(
                [(LEFT_CONTROL, CHORD_KEYS[0]), (LEFT_OPTION, CHORD_KEYS[1])]
                    .map(|(bit, keycode)| PhysicalKey::new(keycode).filter(|_| flags.0 & bit != 0)),
            );
        }
        _ => {}
    }
    time
}

#[cfg(test)]
#[path = "mac_keys_tests.rs"]
mod tests;
