//! The same keys pressed on each system's keyboard give the shared gesture the same chord and hold
//! decisions. Each system's adapter decodes its own native events, as its keys deliver them, and
//! one table of expected effects holds for both. The Mac's decoder is pure and runs on every
//! system; Windows' runs where its types build.

use std::time::{Duration, Instant};

use crate::input::{Edge, Effect, Event, NativeKeys};

/// A key as the user's finger finds it, whatever the system calls it.
#[derive(Clone, Copy)]
enum Finger {
    LeftControl,
    /// Left Alt, which the Mac's keyboard calls left Option.
    LeftAlt,
    RightControl,
    A,
    Escape,
}

#[derive(Clone, Copy)]
enum Step {
    Down(Finger),
    Up(Finger),
    /// Moves the clock to this many milliseconds from the start, firing any deadline due by then.
    At(u64),
}

use Effect::{HoldEnded, HoldStarted, Listening, OpenInput, Resting};
use Finger::{A, Escape, LeftAlt, LeftControl, RightControl};
use Step::{At, Down, Up};

/// The chord's two keys go down together.
const CHORD: [Step; 2] = [Down(LeftControl), Down(LeftAlt)];

/// Each case's keys, and the gesture's decisions they mean on every system.
const CASES: [(&str, &[Step], &[Effect]); 7] = [
    (
        "a chord held past 300 ms holds until a key of it is released",
        &[CHORD[0], CHORD[1], At(350), Up(LeftAlt), Up(LeftControl)],
        &[Listening, HoldStarted, HoldEnded, Resting],
    ),
    (
        "two short taps within 300 ms open input",
        &[
            CHORD[0],
            CHORD[1],
            At(50),
            Up(LeftAlt),
            Up(LeftControl),
            At(150),
            CHORD[0],
            CHORD[1],
            At(200),
            Up(LeftAlt),
            Up(LeftControl),
        ],
        &[Listening, Resting, Listening, Resting, OpenInput],
    ),
    (
        "taps further apart are two first taps",
        &[
            CHORD[0],
            CHORD[1],
            At(50),
            Up(LeftAlt),
            Up(LeftControl),
            At(400),
            CHORD[0],
            CHORD[1],
            At(450),
            Up(LeftAlt),
            Up(LeftControl),
        ],
        &[Listening, Resting, Listening, Resting],
    ),
    (
        "either key first, released in either order",
        &[
            Down(LeftAlt),
            Down(LeftControl),
            At(100),
            Up(LeftControl),
            Up(LeftAlt),
        ],
        &[Listening, Resting],
    ),
    (
        "another key cancels the chord until every key is up",
        &[
            CHORD[0],
            CHORD[1],
            At(100),
            Down(A),
            Up(A),
            At(500),
            Up(LeftAlt),
            Up(LeftControl),
        ],
        &[Listening, Resting],
    ),
    (
        "Esc ends a hold",
        &[
            CHORD[0],
            CHORD[1],
            At(350),
            Down(Escape),
            Up(Escape),
            Up(LeftAlt),
            Up(LeftControl),
        ],
        &[Listening, HoldStarted, HoldEnded, Resting],
    ),
    (
        "right Control is not the chord's",
        &[
            Down(RightControl),
            Down(LeftAlt),
            At(400),
            Up(LeftAlt),
            Up(RightControl),
        ],
        &[],
    ),
];

/// One system's keys: the shared events its adapter decodes from a native key edge or its timer.
trait Keyboard {
    fn edge(&mut self, finger: Finger, edge: Edge) -> Vec<Event>;
    fn deadline(&mut self) -> Vec<Event>;
}

/// The decisions the shared gesture makes from `steps` on `keyboard`.
fn decisions(keyboard: &mut impl Keyboard, steps: &[Step]) -> Vec<Effect> {
    let start = Instant::now();
    let (mut gesture, mut now, mut effects) = (NativeKeys::default(), start, Vec::new());
    let mut feed = |gesture: &mut NativeKeys, events: Vec<Event>, at| {
        for event in events {
            effects.extend(gesture.handle(event, at).into_iter().flatten());
        }
    };
    for &step in steps {
        match step {
            Down(finger) => feed(&mut gesture, keyboard.edge(finger, Edge::Down), now),
            Up(finger) => feed(&mut gesture, keyboard.edge(finger, Edge::Up), now),
            At(ms) => {
                now = start + Duration::from_millis(ms);
                // A hold's threshold and a first tap's window: at most two deadlines in a step.
                for _ in 0..2 {
                    if let Some(due) = gesture.deadline().filter(|&due| due <= now) {
                        feed(&mut gesture, keyboard.deadline(), due);
                    }
                }
            }
        }
    }
    effects
}

/// Every case, each on a fresh keyboard `new` makes.
fn conforms<K: Keyboard>(new: impl Fn() -> K) {
    for (name, steps, effects) in CASES {
        assert_eq!(decisions(&mut new(), steps), effects, "{name}");
    }
}

/// The Mac's event tap's fields, decoded by `mac_keys`.
mod mac {
    use kumochi_protocol::message::ShortcutChord;

    use super::{Finger, Keyboard, conforms};
    use crate::input::{Edge, Event};
    use crate::platform::mac_keys::{self, Chord, Flags, Raw};

    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const FLAGS_CHANGED: u32 = 12;
    /// `kCGEventSourceStateHIDSystemState`: the keyboard's own events.
    const KEYBOARD: i64 = 1;
    /// `NX_NONCOALSESCEDMASK`, which every event carries.
    const NONCOALESCED: u64 = 0x100;

    /// The device bits a modifier sets, and the generic bit any side of it sets.
    fn bits(finger: Finger) -> Option<(u64, u64)> {
        match finger {
            Finger::LeftControl => Some((0x1, 0x4_0000)),
            Finger::RightControl => Some((0x2000, 0x4_0000)),
            Finger::LeftAlt => Some((0x20, 0x8_0000)),
            Finger::A | Finger::Escape => None,
        }
    }

    fn keycode(finger: Finger) -> i64 {
        match finger {
            Finger::LeftControl => 59,
            Finger::RightControl => 62,
            Finger::LeftAlt => 58,
            Finger::A => 0,
            Finger::Escape => 53,
        }
    }

    /// The chord the fingers press, left Control and left Option, whatever the Mac's default.
    fn chord() -> Chord {
        let chord = ShortcutChord::new(1 | 4, None).expect("left Control and left Option");
        Chord::of(chord).expect("two modifiers")
    }

    #[derive(Default)]
    struct Mac {
        /// The device bits down, as the keyboard reports them.
        device: u64,
        /// The flags the decoder last kept.
        kept: Flags,
    }

    impl Mac {
        fn flags(&self) -> u64 {
            let generic = [Finger::LeftControl, Finger::RightControl, Finger::LeftAlt]
                .into_iter()
                .filter_map(bits)
                .filter(|&(device, _)| self.device & device != 0)
                .fold(0, |generic, (_, bit)| generic | bit);
            self.device | generic | NONCOALESCED
        }

        fn decode(&mut self, raw: Raw) -> Vec<Event> {
            let (events, kept) = chord().decode(self.kept, raw, false);
            self.kept = kept;
            events.into_iter().flatten().collect()
        }
    }

    impl Keyboard for Mac {
        fn edge(&mut self, finger: Finger, edge: Edge) -> Vec<Event> {
            let down = edge == Edge::Down;
            let kind = if let Some((device, _)) = bits(finger) {
                self.device = if down {
                    self.device | device
                } else {
                    self.device & !device
                };
                FLAGS_CHANGED
            } else if down {
                KEY_DOWN
            } else {
                KEY_UP
            };
            let raw = mac_keys::raw(kind, || (keycode(finger), 0, self.flags(), KEYBOARD))
                .expect("a kind the tap listens for");
            self.decode(raw)
        }

        fn deadline(&mut self) -> Vec<Event> {
            self.decode(Raw::Deadline)
        }
    }

    /// Mutations: read left Control from right Control's bit; decode the deadline as nothing.
    #[test]
    fn the_macs_keys_make_the_shared_decisions() {
        conforms(Mac::default);
    }
}

/// Windows' Raw Input records, named by `raw::key_event` and banked by `Physical`, as its
/// dispatcher decodes them.
#[cfg(windows)]
mod windows {
    use ::windows::Win32::Foundation::HANDLE;
    use ::windows::Win32::UI::WindowsAndMessaging::{RI_KEY_BREAK, RI_KEY_E0};

    use super::{Finger, Keyboard, conforms};
    use crate::input::{Edge, Event};
    use crate::platform::windows::keys::physical::Physical;
    use crate::platform::windows::keys::raw::key_event;

    #[derive(Default)]
    struct Windows {
        physical: Physical,
    }

    /// A key's make code and whether it carries the E0 prefix.
    fn make(finger: Finger) -> (u16, bool) {
        match finger {
            Finger::LeftControl => (0x1D, false),
            Finger::RightControl => (0x1D, true),
            Finger::LeftAlt => (0x38, false),
            Finger::A => (0x1E, false),
            Finger::Escape => (0x01, false),
        }
    }

    impl Keyboard for Windows {
        fn edge(&mut self, finger: Finger, edge: Edge) -> Vec<Event> {
            let (make, e0) = make(finger);
            let flags = [(edge == Edge::Up, RI_KEY_BREAK), (e0, RI_KEY_E0)]
                .into_iter()
                .filter(|&(set, _)| set)
                .fold(0, |flags, (_, bit)| flags | bit);
            let flags = u16::try_from(flags).expect("Raw Input's key flags fit 16 bits");
            let device = HANDLE(std::ptr::without_provenance_mut(1));
            let slot = make | (u16::from(e0) << 8);
            self.physical
                .key(device, slot, key_event(make, flags), None, None)
                .map(|(event, _, _)| event)
                .into_iter()
                .collect()
        }

        /// The dispatcher's one-shot timer delivers the deadline as it is.
        fn deadline(&mut self) -> Vec<Event> {
            vec![Event::Deadline]
        }
    }

    /// Mutation: name E0 0x1D as left Ctrl.
    #[test]
    fn windows_keys_make_the_shared_decisions() {
        conforms(Windows::default);
    }
}
