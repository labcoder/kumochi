//! The dock's keys on the Mac: shell-core's event tap feeding the shared [`Hold`], whose talk Esc
//! is a Carbon hot key: Esc with the held chord's modifiers, the default's or the saved custom
//! one's. Plain Esc is the pointer's own lease, which the keys never hold. `REPORT` wires `Keys`,
//! so `watch` makes the tap once, and the shortcut router uses it as its listener: a chord counts
//! only on the router's lease. A refused tap, as without Input Monitoring, or a lost one tells the
//! pump `KeysLost` and loses the hold, and a lost hold drops the tap.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{GestureId, ShortcutChord};
use kumochi_shell_core::escape::TalkEscape;
use kumochi_shell_core::input::{Event, shortcut as custom};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::delivery::{Deliver, EventTime};
use kumochi_shell_core::platform::macos::escape::{self, MacEscape};
use kumochi_shell_core::platform::macos::keys::{self as tap, KeysRefused, MacKeys};
use kumochi_shell_core::presence::role::{Capability, Role};
use kumochi_shell_core::voice::gates::CutView;
use nsh_platform_macos::objc2::MainThreadMarker;

use super::{Mac, shortcut};
use crate::platform::keys::{ChordKeys, Hold, Legacy};
use crate::platform::shell::{KeysLoss, NativeEvent};
use crate::platform::{Host, Watch};

/// What the Mac's keys lend the hold.
struct Chord;

impl ChordKeys for Chord {
    type Talk = MacEscape;

    fn take_talk(&self, talk: &mut TalkEscape<MacEscape>, custom: Option<ShortcutChord>) -> bool {
        MainThreadMarker::new().is_some_and(|mtm| {
            let register = || match custom {
                Some(chord) => MacEscape::register_with_chord(mtm, chord, talk_pressed),
                None => MacEscape::register_talk(mtm, talk_pressed),
            };
            talk.acquire(register).is_ok()
        })
    }

    fn escape_trusted(&self) -> bool {
        escape::talk_trusted()
    }

    fn legacy() -> Legacy {
        shortcut::legacy()
    }

    fn pointer() -> Option<ReleasePointer> {
        <Mac as Watch>::cursor().map(ReleasePointer)
    }

    fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
        <Mac as Watch>::pointed()
    }

    fn input_stamp() -> u64 {
        tap::input_stamp()
    }
}

/// The hold the tap feeds, the tap, and the stamp the armed keys deliver under, one per UI
/// thread for the process's life.
struct Dock {
    hold: Rc<Hold<Chord>>,
    /// Shared with a talk Esc press while it delivers, so a loss meanwhile can drop the tap.
    keys: RefCell<Option<Rc<MacKeys>>>,
    /// The stamp `arm` took for the keys, which a claimed Esc pulls the hold with.
    stamp: u64,
}

thread_local! {
    static DOCK: OnceCell<Dock> = const { OnceCell::new() };
}

/// What the tap tells when it can no longer hear the keys.
type Lost = Box<dyn Fn(KeysRefused)>;

/// Keeps the link and the route to the pump, and hears the keys if `REPORT` wires them.
pub(super) fn watch(link: LinkHandle, route: Sender<NativeEvent>, cuts: CutView) {
    watch_with(
        link,
        route,
        cuts,
        Mac::REPORT.get(Role::Keys),
        |deliver, lost, checking| {
            let mtm = MainThreadMarker::new().ok_or(KeysRefused::Tap)?;
            MacKeys::arm(mtm, deliver, lost, checking)
        },
    );
}

/// `watch`, with the keys' capability as `REPORT` gives it and what makes the tap.
pub(super) fn watch_with(
    link: LinkHandle,
    route: Sender<NativeEvent>,
    cuts: CutView,
    keys: Capability,
    make: impl FnOnce(Deliver, Lost, fn() -> bool) -> Result<MacKeys, KeysRefused>,
) {
    let hold = Rc::new(Hold::new(link, route, cuts, drop_keys));
    let checking = || dock_hold().is_some_and(|hold| hold.live().checking());
    let armed = (keys == Capability::Available)
        .then(|| arm(&hold, Chord, |deliver, lost| make(deliver, lost, checking)))
        .flatten();
    let (keys, stamp) = match armed {
        Some((keys, stamp)) => (Some(Rc::new(keys)), stamp),
        None => (None, 0),
    };
    if let Some(keys) = &keys {
        shortcut::armed(keys);
    }
    let dock = Dock {
        hold,
        keys: RefCell::new(keys),
        stamp,
    };
    DOCK.with(|cell| cell.set(dock)).ok();
}

/// Gives the talk Esc back if `gesture`'s keys still hold it: the pump's owner refused that hold.
pub(super) fn release_talk(gesture: GestureId) {
    DOCK.with(|cell| {
        if let Some(dock) = cell.get() {
            dock.hold.release_talk(gesture);
        }
    });
}

/// Follows `chord` as the saved custom chord, from the next neutral.
pub(super) fn follow(chord: ShortcutChord) {
    if let Some(hold) = dock_hold() {
        hold.follow(chord);
    }
}

/// The saved custom chord's `event` from the tap; returns what it needs next.
pub(super) fn hear(event: custom::Event, at: EventTime) -> custom::Wants {
    dock_hold().map_or(custom::Wants::Neutral, |hold| hold.hear(&Chord, event, at))
}

fn dock_hold() -> Option<Rc<Hold<Chord>>> {
    DOCK.with(|cell| cell.get().map(|dock| Rc::clone(&dock.hold)))
}

/// Makes the keys with `make`, each event going through `hold` with `chord`'s help, and gives the
/// stamp it took with them. A refusal, or a later loss the keys tell, tells the pump `KeysLost`
/// and loses the hold.
fn arm<K: ChordKeys + 'static, T>(
    hold: &Rc<Hold<K>>,
    chord: K,
    make: impl FnOnce(Deliver, Lost) -> Result<T, KeysRefused>,
) -> Option<(T, u64)> {
    let stamp = hold.next_stamp()?;
    let delivering = Rc::downgrade(hold);
    let deliver: Deliver = Box::new(move |event, at| {
        let hold = delivering.upgrade()?;
        let deadline = deliver_event(&hold, &chord, stamp, event, at);
        if let Some(keys) = dock_keys() {
            shortcut::heard(event, &keys);
        }
        deadline
    });
    let losing = Rc::downgrade(hold);
    let lost: Lost = Box::new(move |why| {
        if let Some(hold) = losing.upgrade() {
            lose(&hold, why);
        }
    });
    make(deliver, lost)
        .map(|made| (made, stamp))
        .map_err(|why| lose(hold, why))
        .ok()
}

/// Delivers `event` to the hold, then tells the pump of a double tap's open; returns the gesture's
/// next deadline. The tap gives no plain Esc: that is the pointer's.
fn deliver_event<K: ChordKeys>(
    hold: &Hold<K>,
    chord: &K,
    stamp: u64,
    event: Event,
    at: EventTime,
) -> Option<Instant> {
    let delivered = hold.deliver(stamp, chord, event, at, || None);
    if let Some(effect) = delivered.open_input {
        hold.send(NativeEvent::Keys { stamp, effect });
    }
    delivered.deadline
}

/// The keys can't be heard: the pump fails them for good, told whether a grant would help.
fn lose<K: ChordKeys>(hold: &Hold<K>, why: KeysRefused) {
    tracing::warn!(%why, "the dock's keys can't be heard");
    hold.send(NativeEvent::KeysLost(match why {
        KeysRefused::NotGranted => KeysLoss::NotGranted,
        KeysRefused::Tap | KeysRefused::Disabled => KeysLoss::Failed,
    }));
    hold.lose();
}

/// The hold was lost: the router lets go of the tap, which stops hearing the keyboard.
fn drop_keys() {
    shortcut::disarm();
    let keys = DOCK.with(|cell| cell.get().and_then(|dock| dock.keys.borrow_mut().take()));
    drop(keys);
}

/// The dock's tap, while it hears the keys.
fn dock_keys() -> Option<Rc<MacKeys>> {
    DOCK.with(|cell| cell.get().and_then(|dock| dock.keys.borrow().clone()))
}

/// Whether the link to the pump is quitting or restarting, so a held pull must retire.
pub(super) fn stopping() -> bool {
    DOCK.with(|cell| cell.get().is_some_and(|dock| dock.hold.stopping()))
}

/// The talk Esc was pressed: the gesture ends with a `Reset`, as Windows' talk Esc ends it.
fn talk_pressed() {
    if let Some(keys) = dock_keys() {
        keys.reset();
    }
}

/// A claimed plain Esc: the hold is pulled through its own cancellation, never an ordinary end,
/// and the shortcut continuity is broken. Plain Carbon Esc is independent of the tap, so without
/// one a drawing's hold may still be tracked, and the pull still runs.
pub(super) fn pull_escape() {
    let Some((hold, stamp)) =
        DOCK.with(|cell| cell.get().map(|dock| (Rc::clone(&dock.hold), dock.stamp)))
    else {
        return;
    };
    match dock_keys() {
        Some(keys) => keys.on_claimed_plain_escape(|at| {
            hold.pull_escape(stamp, &Chord, EventTime::new(at));
        }),
        None => hold.pull_escape(stamp, &Chord, EventTime::new(Instant::now())),
    }
    // The pull can end the hold and drop the keys inside it: rearm only from the live ones.
    if let Some(keys) = dock_keys() {
        shortcut::heard(Event::Escape, &keys);
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
