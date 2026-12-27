//! Checked edges for capture, practice and the live talk shortcut.

use std::{
    fmt,
    time::{Duration, Instant},
};

use kumochi_protocol::message::ShortcutChord;

use super::{Edge, Effect, Phase, PhysicalKey, TalkHeld, Timing};

pub mod binding;
pub mod capture;

/// The talk chord while none is stored, which this platform's adapter chooses.
pub const DEFAULT: ShortcutChord = crate::platform::DEFAULT_CHORD;

/// How often a live hold proves its keys are still down, since a release that's never told would
/// leave it listening.
const RECHECK: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
struct Recheck {
    due: Instant,
    /// None until a sample has seen the whole chord, then the keys last seen up.
    missing: Option<TalkHeld>,
}

impl Recheck {
    fn awaiting_release(self) -> bool {
        self.missing.is_some_and(|up| up != TalkHeld::default())
    }

    fn allows(self, id: PhysicalKey, edge: Edge, read: Instant) -> bool {
        self.missing.is_none_or(|up| {
            up == TalkHeld::default()
                || (edge == Edge::Up && read < self.due && up.0.contains(&Some(id)))
        })
    }

    fn check(&mut self, now: Instant, expected: TalkHeld, sample: Option<TalkHeld>) -> bool {
        self.due = self.due.max(now) + RECHECK;
        let Some(held) = sample else {
            return true;
        };
        if self.awaiting_release()
            || held
                .0
                .iter()
                .flatten()
                .any(|id| !expected.0.contains(&Some(*id)))
        {
            return false;
        }
        let up = TalkHeld(
            expected
                .0
                .map(|key| key.filter(|id| !held.0.contains(&Some(*id)))),
        );
        if self.missing.is_some() || up == TalkHeld::default() {
            self.missing = Some(up);
        }
        true
    }
}

/// The sided modifiers in the normalized shortcut mask. Right Alt cannot participate.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    LeftControl,
    RightControl,
    LeftAlt,
    LeftShift,
    RightShift,
    LeftWin,
    RightWin,
}

impl Modifier {
    pub(crate) const fn bit(self) -> u8 {
        1 << match self {
            Self::LeftControl => 0,
            Self::RightControl => 1,
            Self::LeftAlt => 2,
            Self::LeftShift => 4,
            Self::RightShift => 5,
            Self::LeftWin => 6,
            Self::RightWin => 7,
        }
    }
}

/// A key's meaning, separate from its device-specific identity.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Modifier(Modifier),
    Function(u8),
    Other,
}

impl fmt::Debug for Modifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Modifier(..)")
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// An ordered observation from one desktop, layout and input generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The adapter has positively established neutral for a new generation.
    Neutral,
    /// An eligible raw edge, with the exact set of bound participants proven down after
    /// the edge. Identities must be unique per physical key and device within the generation.
    Key {
        id: PhysicalKey,
        key: Key,
        edge: Edge,
        held: TalkHeld,
    },
    /// A scheduled deadline with fresh proof of the held participants, not a timer alone.
    Deadline { due: Instant, held: TalkHeld },
    /// Coverage or physical evidence couldn't be proved. Use this for Esc, right Alt/AltGr
    /// ambiguity, stale known makes, device or layout changes, disconnect and rebinding.
    Uncertain,
}

/// Pure gesture effects, with cancellation distinguished from a participating release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reduction {
    pub effects: [Option<Effect>; 3],
    /// Revoke existing release and queued effects for this generation, even if no hold is active.
    pub cancelled: bool,
    /// Only a proven repeat of this exact, still-held key can be exempt from screen invalidation.
    pub repeat: Option<PhysicalKey>,
}

/// What a reader of checked keys wants from its adapter next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wants {
    /// Every key proved up, before any key counts.
    Neutral,
    /// The chord's own keys only: none of them is down and no first tap is waiting for a second.
    Chord,
    /// Every key, and fresh proof of the held ones at this deadline.
    Keys(Option<Instant>),
}

/// The shortcut input boundary. Creating it never registers keys or enables voice or screen input.
#[derive(Clone, Copy)]
pub struct Shortcut {
    chord: ShortcutChord,
    timing: Timing,
    held: TalkHeld,
    coverage: (u64, Option<Instant>),
}

impl fmt::Debug for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Shortcut(..)")
    }
}

impl Shortcut {
    /// Starts disarmed. Use the current generation as the lower bound so callbacks
    /// queued before rebinding cannot arm a replacement.
    #[must_use]
    pub fn new(chord: ShortcutChord, generation_floor: u64) -> Self {
        Self {
            chord,
            timing: Timing {
                phase: Phase::Blocked,
                ..Timing::default()
            },
            held: TalkHeld([None; 4]),
            coverage: (generation_floor, None),
        }
    }

    /// The next shared hold or double-tap deadline.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.timing.deadline()
    }

    /// The exact participants remaining after this observation, including the function key.
    #[must_use]
    pub fn held(&self) -> TalkHeld {
        self.held
    }

    /// The adapter must positively verify the desktop, layout, right-Alt-up state and
    /// participant evidence before issuing a key or deadline. A pending raw event, an
    /// unchanged layout or elapsed time alone is not evidence. Only a newer generation's
    /// neutral observation can rearm after loss; callbacks from retired generations are ignored.
    /// The adapter owns bounded active coverage: on expiry it must send `Uncertain`
    /// before accepting another edge. A gesture deadline is not a coverage watchdog.
    /// Use the observation's timestamp, not the time a deferred effect reaches its owner.
    pub fn reduce(&mut self, generation: u64, event: Event, now: Instant) -> Reduction {
        let (current, last) = self.coverage;
        if generation < current {
            return Reduction::default();
        }
        if generation == current
            && let Some(last) = last
        {
            if event == Event::Neutral || matches!(self.timing.phase, Phase::Blocked) {
                return Reduction::default();
            }
            if matches!(event, Event::Deadline { due, .. } if self.deadline() != Some(due)) {
                return Reduction::default();
            }
            if now < last {
                return self.cancel();
            }
            self.coverage.1 = Some(now);
            return match event {
                Event::Key {
                    id,
                    key,
                    edge,
                    held,
                } => self.key(id, key, edge, held, now),
                Event::Deadline { held, .. } => {
                    if !same_keys(self.held, held) {
                        return self.cancel();
                    }
                    Reduction {
                        effects: [self.timing.advance(now), None, None],
                        ..Reduction::default()
                    }
                }
                Event::Uncertain => self.cancel(),
                Event::Neutral => Reduction::default(),
            };
        }
        let cancelled = self.cancel();
        self.coverage = (generation, Some(now));
        if event == Event::Neutral {
            self.timing.phase = Phase::Ready;
        }
        cancelled
    }

    /// Whether `chord` has `key`.
    #[must_use]
    pub fn has(chord: ShortcutChord, key: Key) -> bool {
        match key {
            Key::Modifier(side) => chord.modifiers() & side.bit() != 0,
            Key::Function(n) => chord.function() == Some(n),
            Key::Other => false,
        }
    }

    fn cancel(&mut self) -> Reduction {
        if matches!(self.timing.phase, Phase::Blocked) {
            return Reduction::default();
        }
        self.held = TalkHeld([None; 4]);
        Reduction {
            effects: self.timing.cancel(),
            cancelled: true,
            repeat: None,
        }
    }

    fn key(
        &mut self,
        id: PhysicalKey,
        key: Key,
        edge: Edge,
        proof: TalkHeld,
        now: Instant,
    ) -> Reduction {
        let mask = self.chord.modifiers();
        let count = |bits: u8| usize::try_from(bits.count_ones()).expect("at most eight mask bits");
        let modifiers = count(mask);
        let index = match key {
            _ if !Self::has(self.chord, key) => return self.cancel(),
            Key::Modifier(side) => count(mask & (side.bit() - 1)),
            _ => modifiers,
        };
        let (complete, repeat) = match (edge, self.held.0[index]) {
            (Edge::Down, Some(owner)) if owner == id => (false, Some(id)),
            (Edge::Down, None) if !self.held.0.contains(&Some(id)) => {
                if matches!(key, Key::Function(_))
                    && !self.held.0[..modifiers].iter().all(Option::is_some)
                {
                    return self.cancel();
                }
                self.held.0[index] = Some(id);
                let complete = (matches!(key, Key::Function(_)) || self.chord.function().is_none())
                    && self.held.0[..modifiers].iter().all(Option::is_some);
                (complete, None)
            }
            (Edge::Up, Some(owner)) if owner == id => {
                self.held.0[index] = None;
                (false, None)
            }
            _ => return self.cancel(),
        };
        if !same_keys(self.held, proof) {
            return self.cancel();
        }
        let threshold = self.timing.advance(now);
        let effects = match (edge, self.timing.phase) {
            (Edge::Down, Phase::Ready) if complete => self.timing.start(now),
            (Edge::Up, Phase::Active { .. }) => self.timing.finish(now, threshold),
            _ => [threshold, None, None],
        };
        Reduction {
            effects,
            cancelled: false,
            repeat,
        }
    }
}

fn same_keys(expected: TalkHeld, proof: TalkHeld) -> bool {
    expected.0.iter().flatten().count() == proof.0.iter().flatten().count()
        && expected
            .0
            .into_iter()
            .flatten()
            .all(|id| proof.0.contains(&Some(id)))
}

/// Feedback only; no live input effect leaves a practice attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Practiced {
    HoldDetected,
    Held,
    DoubleTap,
    Cancelled,
}

/// One focused rehearsal. A hold can be acknowledged before the attempt ends on release.
#[derive(Debug)]
pub struct Practice {
    shortcut: Shortcut,
    pending: Option<Practiced>,
    ended: bool,
}

impl Practice {
    #[must_use]
    pub fn new(chord: ShortcutChord) -> Self {
        Self {
            shortcut: Shortcut::new(chord, 1),
            pending: None,
            ended: false,
        }
    }

    /// The next check while the chord is down and can still become a hold.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        if !self.ended
            && matches!(
                self.shortcut.timing.phase,
                Phase::Active { holding: false, .. }
            )
        {
            self.shortcut.deadline()
        } else {
            None
        }
    }

    pub fn observe(&mut self, event: Event, now: Instant) -> Option<Practiced> {
        if self.ended {
            return None;
        }
        let reduced = self.shortcut.reduce(1, event, now);
        if reduced.cancelled || event == Event::Uncertain {
            self.ended = true;
            return Some(Practiced::Cancelled);
        }
        if reduced.effects.contains(&Some(Effect::HoldEnded)) {
            self.pending = Some(Practiced::Held);
        } else if reduced.effects.contains(&Some(Effect::HoldStarted)) {
            return Some(Practiced::HoldDetected);
        }
        if reduced.effects.contains(&Some(Effect::OpenInput)) {
            self.pending = Some(Practiced::DoubleTap);
        }
        if self.shortcut.held().0 == [None; 4]
            && let Some(outcome) = self.pending.take()
        {
            self.ended = true;
            return Some(outcome);
        }
        None
    }
}

/// The live chord, heard from any window. Practice's recognizer, which any doubt cancels
/// and only the next neutral arms again.
#[derive(Clone, Copy)]
pub struct Live {
    shortcut: Shortcut,
    generation: u64,
    /// When each held key's press was queued, in keyboard ticks, in `shortcut.held`'s order.
    queued: [Option<u64>; 4],
    first_press: Option<u64>,
    /// While holding: when its keys are proved next, and those the last proof found up.
    recheck: Option<Recheck>,
}

// Shows no key or press time, which would tell what was typed and when.
impl fmt::Debug for Live {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Live(..)")
    }
}

impl Live {
    #[must_use]
    pub fn new(chord: ShortcutChord) -> Self {
        Self {
            shortcut: Shortcut::new(chord, 1),
            generation: 0,
            queued: [None; 4],
            first_press: None,
            recheck: None,
        }
    }

    #[must_use]
    pub fn chord(&self) -> ShortcutChord {
        self.shortcut.chord
    }

    #[must_use]
    pub fn wants(&self) -> Wants {
        if matches!(self.shortcut.timing.phase, Phase::Blocked) {
            Wants::Neutral
        } else if self.engaged() || self.shortcut.held != TalkHeld::default() {
            let recheck = self.recheck.map(|check| check.due);
            Wants::Keys(self.shortcut.deadline().or(recheck))
        } else {
            Wants::Chord
        }
    }

    /// The chord is down.
    #[must_use]
    pub fn pressed(&self) -> bool {
        matches!(self.shortcut.timing.phase, Phase::Active { .. })
    }

    /// The chord is down, or its first tap's window is still open.
    #[must_use]
    pub fn engaged(&self) -> bool {
        self.pressed() || self.shortcut.timing.first_tap.is_some()
    }

    #[must_use]
    pub fn held(&self) -> TalkHeld {
        self.shortcut.held
    }

    /// When the first of the held keys was pressed, in keyboard ticks, if every press is known. A
    /// key counts until the event after its release, since that release can still start a hold.
    #[must_use]
    pub fn first_press(&self) -> Option<u64> {
        self.first_press
    }

    /// What `event` counts as when it's read at `read`. Once a key was found up, only that key's
    /// release, read before the next proof is due, ends the hold as one, however late the timer
    /// runs.
    #[must_use]
    pub fn admit(&self, event: Event, read: Instant) -> Event {
        match (event, self.recheck) {
            (Event::Key { id, edge, .. }, Some(check)) if !check.allows(id, edge, read) => {
                Event::Uncertain
            }
            _ => event,
        }
    }

    /// Reads `event`, which happened at `now` and was queued at keyboard tick `queued`. Keyboard
    /// ticks can be coarser than the deadline's clock, so an event never counts as earlier than
    /// the one before it.
    ///
    /// A hold's keys are proved again every [`RECHECK`]. The key state can show a release before
    /// its event is read, so a proof that only misses keys waits for that event until the next one.
    /// That one cancels, even with the key down again, since a press can't undo a lost release. Any
    /// other key down cancels at once.
    pub fn observe(&mut self, event: Event, now: Instant, queued: Option<u64>) -> Reduction {
        let sample = match event {
            Event::Deadline { held, .. } => Some(held),
            _ => None,
        };
        self.read(event, now, queued, sample)
    }

    #[must_use]
    pub fn checking(&self) -> bool {
        self.recheck.is_some()
    }

    #[must_use]
    pub fn awaiting_release(&self) -> bool {
        self.recheck.is_some_and(Recheck::awaiting_release)
    }

    pub(super) fn read(
        &mut self,
        mut event: Event,
        now: Instant,
        queued: Option<u64>,
        sample: Option<TalkHeld>,
    ) -> Reduction {
        if let Event::Deadline { due, .. } = event
            && let Some(check) = &mut self.recheck
            && due == check.due
        {
            if check.check(now, self.shortcut.held, sample) {
                return Reduction::default();
            }
            event = Event::Uncertain;
        }
        if event == Event::Neutral {
            self.generation += 1;
        }
        let now = self.shortcut.coverage.1.map_or(now, |last| now.max(last));
        let (before, ticks) = (self.shortcut.held, self.queued);
        let reduced = self.shortcut.reduce(self.generation, event, now);
        for (index, slot) in self.queued.iter_mut().enumerate() {
            if self.shortcut.held.0[index] != before.0[index] {
                *slot = self.shortcut.held.0[index].and(queued);
            }
        }
        let pressed = before
            .0
            .iter()
            .zip(ticks)
            .chain(self.shortcut.held.0.iter().zip(self.queued));
        self.first_press = pressed
            .filter(|(key, _)| key.is_some())
            .map(|(_, queued)| queued)
            .min()
            .flatten();
        let holding = matches!(
            self.shortcut.timing.phase,
            Phase::Active { holding: true, .. }
        );
        self.recheck = holding.then(|| {
            self.recheck.unwrap_or_else(|| Recheck {
                due: now + RECHECK,
                missing: sample
                    .filter(|held| same_keys(self.held(), *held))
                    .map(|_| TalkHeld::default()),
            })
        });
        reduced
    }
}

#[cfg(test)]
#[path = "shortcut_tests.rs"]
mod tests;
