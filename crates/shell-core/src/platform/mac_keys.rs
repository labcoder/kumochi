//! The Mac's key events as the shared gesture reads them. Pure, with no system calls, so every
//! system's tests run it: the Mac's event tap hands each event here with the flags it last saw
//! and whether secure input is on. How it fits: docs/development/input.md, "The Mac's key events".

use std::time::{Duration, Instant};

use kumochi_protocol::message::ShortcutChord;

use crate::input::shortcut::{DEFAULT, Modifier};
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

const ESCAPE: u16 = 53;
/// Where a posted key's slot starts, so another process's events never share a key's slot with
/// the keyboard's, as Windows banks each keyboard.
const POSTED_BANK: u16 = 512;
/// How often a hold whose keys are down checks the grant is still there: a revoke may come with
/// no event, and the keys' release would then never be seen.
// shortcut: the tick bounds a revoked hold at a quarter second; drop it if Apple documents a
// revoke notification.
pub(crate) const TICK: Duration = Duration::from_millis(250);

/// The `CGEventType`s the tap hears: the two it is disabled by, and the three it listens for.
const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
/// `kCGEventSourceStateHIDSystemState`: the keyboard's own events.
const HID_SYSTEM_STATE: i64 = 1;

/// Carbon's `cmdKey`, `shiftKey`, `optionKey` and `controlKey`, which name no side.
const CARBON_COMMAND: u32 = 0x0100;
const CARBON_SHIFT: u32 = 0x0200;
const CARBON_OPTION: u32 = 0x0800;
const CARBON_CONTROL: u32 = 0x1000;

/// Each sided modifier in its chord bit's order: its keycode, its device-dependent bit
/// (`NX_DEVICE*KEYMASK`), its Carbon modifier and the chord modifier it is. Right Option sits where
/// `AltGr` does, which no chord can use.
pub(crate) const SIDED: [(u16, u64, u32, Option<Modifier>); 8] = [
    (59, 0x1, CARBON_CONTROL, Some(Modifier::LeftControl)),
    (62, 0x2000, CARBON_CONTROL, Some(Modifier::RightControl)),
    (58, 0x20, CARBON_OPTION, Some(Modifier::LeftAlt)),
    (61, 0x40, CARBON_OPTION, None),
    (56, 0x2, CARBON_SHIFT, Some(Modifier::LeftShift)),
    (60, 0x4, CARBON_SHIFT, Some(Modifier::RightShift)),
    (55, 0x8, CARBON_COMMAND, Some(Modifier::LeftWin)),
    (54, 0x10, CARBON_COMMAND, Some(Modifier::RightWin)),
];
/// fn's keycode and device bit, which no chord can use either.
pub(crate) const FN: (u16, u64) = (63, 0x80_0000);

/// The talk chord as the tap reads it: its two keys' keycodes and device bits, in their chord
/// bits' order, which the gesture's `ChordFirst` and `ChordSecond` follow.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chord {
    keys: [(u16, u64); 2],
    carbon: u32,
}

// Shows no keys, as the chord's own Debug doesn't.
impl std::fmt::Debug for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chord(..)")
    }
}

/// The default chord, which the tap decodes; a saved custom one is `mac_focused`'s.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the Mac's tap and talk Esc read it")
)]
pub(crate) const TALK: Chord =
    Chord::of(DEFAULT).expect("the default chord is two modifiers alone");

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

/// The Carbon modifiers of `chord`'s keys, which don't tell the sides apart.
pub(crate) const fn carbon(chord: ShortcutChord) -> u32 {
    let mut carbon = 0;
    let mut row = 0;
    while row < SIDED.len() {
        if let (.., mask, Some(modifier)) = SIDED[row]
            && chord.modifiers() & modifier.bit() != 0
        {
            carbon |= mask;
        }
        row += 1;
    }
    carbon
}

impl Chord {
    /// `chord`'s two keys, when it is two modifiers alone, as the gesture's chord is; else none.
    pub(crate) const fn of(chord: ShortcutChord) -> Option<Self> {
        if chord.function().is_some() {
            return None;
        }
        let mut keys = [(0, 0); 2];
        let mut found = 0;
        let mut row = 0;
        while row < SIDED.len() {
            if let (keycode, bit, _, Some(modifier)) = SIDED[row]
                && chord.modifiers() & modifier.bit() != 0
            {
                if found == keys.len() {
                    return None;
                }
                keys[found] = (keycode, bit);
                found += 1;
            }
            row += 1;
        }
        if found == keys.len() {
            Some(Self {
                keys,
                carbon: carbon(chord),
            })
        } else {
            None
        }
    }

    /// The Carbon modifiers of the chord's keys, which its talk Esc holds.
    pub(crate) const fn carbon(self) -> u32 {
        self.carbon
    }

    const fn bits(self) -> u64 {
        self.keys[0].1 | self.keys[1].1
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn down(self, flags: Flags) -> [bool; 2] {
        self.keys.map(|(_, bit)| flags.0 & bit != 0)
    }

    fn has(self, keycode: u16) -> bool {
        self.keys.iter().any(|&(code, _)| code == keycode)
    }

    /// The gesture events `raw` means, in order, given the flags last seen and whether secure
    /// input is on now, and the flags to keep for the next event. The chord's edges are the
    /// flags' change, so any keyboard event repairs a missed press. A missed release can't be
    /// repaired as one: nothing heard when the key rose, so it becomes `Reset`, which cancels a
    /// hold where a release would send it. A posted event's flags say
    /// nothing of the keyboard's modifiers, so it keeps the flags last seen and gives only its own
    /// key's edges. While secure input is on, the keys typed may be hidden and can't cancel the
    /// chord, so its edges and the deadline become `Reset`.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether secure input is on, as the tap reads it for each event"
    )]
    pub(crate) fn decode(self, prev: Flags, raw: Raw, secure: bool) -> ([Option<Event>; 4], Flags) {
        let (flags, posted, keys) = match raw {
            Raw::TapDisabled | Raw::Lifecycle => return (only(Event::Reset), prev),
            Raw::Deadline if secure => return (only(Event::Reset), prev),
            Raw::Deadline => return (only(Event::Deadline), prev),
            Raw::FlagsChanged {
                keycode,
                flags,
                posted,
            } => (
                flags,
                posted,
                self.modifier(keycode, (!posted).then_some(flags)),
            ),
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
            (self.keys[0].1, Key::ChordFirst),
            (self.keys[1].1, Key::ChordSecond),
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
        // One keyboard event is one key's edge. A chord key that reads up in another key's
        // event, or goes down again while it reads down, lost its release.
        let own = match raw {
            Raw::FlagsChanged {
                keycode,
                posted: false,
                ..
            } => Some(keycode),
            _ => None,
        };
        let lost = self.keys.iter().any(|&(keycode, bit)| {
            prev.0 & bit != 0 && (own == Some(keycode)) == (flags.0 & bit != 0)
        });
        let chord = if lost || secure && chord.iter().any(Option::is_some) {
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

    /// Whether exactly the chord is down: its two keys in `flags`, no other modifier there, and no
    /// other key down as `down` reads a keycode's state.
    pub(crate) fn exact(self, mut down: impl FnMut(u16) -> bool, flags: Flags) -> bool {
        let modifiers = SIDED
            .iter()
            .fold(FN.1, |modifiers, &(_, bit, ..)| modifiers | bit);
        flags.0 & modifiers == self.bits()
            && (0..128)
                .filter(|&keycode| !self.has(keycode))
                .all(|keycode| !down(keycode))
    }

    /// A modifier's own edge, read from the keyboard's `flags`. The chord's come from the flags
    /// instead. Caps Lock, any modifier with no bit of its own, and any posted one, whose flags
    /// carry no side bits, report only a toggle, so they go down and up at once.
    fn modifier(self, keycode: u16, flags: Option<Flags>) -> [Option<Event>; 2] {
        if self.has(keycode) {
            return [None; 2];
        }
        let bit = SIDED
            .iter()
            .map(|&(code, bit, ..)| (code, bit))
            .chain([FN])
            .find(|&(code, _)| code == keycode)
            .map(|(_, bit)| bit);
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

    /// When the tap's timer fires next: at the gesture's deadline, and while a chord key is down
    /// in `flags`, at the next grant tick if that comes first. At rest, never.
    pub(crate) fn next_fire(
        self,
        deadline: Option<Instant>,
        flags: Flags,
        now: Instant,
    ) -> Option<Instant> {
        let tick = (flags.0 & self.bits() != 0).then(|| now + TICK);
        match (deadline, tick) {
            (Some(deadline), Some(tick)) => Some(deadline.min(tick)),
            (deadline, tick) => deadline.or(tick),
        }
    }

    /// The chord key `event` is of, as [`Chord::event_time`] names the ones a release still holds.
    pub(crate) fn physical(self, event: Event) -> Option<PhysicalKey> {
        let (keycode, _) = match event {
            Event::Key {
                key: Key::ChordFirst,
                ..
            } => self.keys[0],
            Event::Key {
                key: Key::ChordSecond,
                ..
            } => self.keys[1],
            _ => return None,
        };
        PhysicalKey::new(keycode)
    }

    /// One decoded `event`'s timing, as the tap heard it at `at` with `flags` after it. A chord
    /// key's press carries `queued`, the keyboard tick its event was stamped with, and a keyboard
    /// event carries `read`, the exact chord read a re-arm runs. A chord key's release says which
    /// chord keys are still down.
    pub(crate) fn event_time(
        self,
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
                key: Key::ChordFirst | Key::ChordSecond,
                edge: Edge::Down,
            } => time.queued_press = queued,
            Event::Key {
                key: Key::ChordFirst | Key::ChordSecond,
                edge: Edge::Up,
            } => {
                let [first, second] = self
                    .keys
                    .map(|(keycode, bit)| PhysicalKey::new(keycode).filter(|_| flags.0 & bit != 0));
                time.held = TalkHeld([first, second, None, None]);
            }
            _ => {}
        }
        time
    }
}

fn only(event: Event) -> [Option<Event>; 4] {
    [Some(event), None, None, None]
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

#[cfg(test)]
#[path = "mac_keys_tests.rs"]
mod tests;
