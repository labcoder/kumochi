//! The committed preference and the listener's checked handover.

use kumochi_protocol::message::{ShortcutChord, ShortcutView};

use super::{Practiced, capture::Outcome};
use crate::platform::LAST_FUNCTION;

/// What the current editor asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Capture,
    Try,
    Save,
    Restore,
    Leave,
}

/// The one listener mode requested by the binding owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Off,
    Default,
    /// The saved custom chord, heard from any window.
    Custom(ShortcutChord),
    Capture(u64),
    Practice(u64, ShortcutChord),
    Check(u64, ShortcutChord),
}

impl Target {
    /// Whether this route talks and opens Chat, rather than editing or nothing.
    #[must_use]
    pub fn live(self) -> bool {
        matches!(self, Self::Default | Self::Custom(_))
    }
}

/// Changes only when the binding owner retires the last route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub serial: u64,
    pub target: Target,
}

/// A checked change that may be sent on its original Settings pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Write {
    serial: u64,
    pair: u64,
    value: Option<ShortcutChord>,
}

impl Write {
    #[must_use]
    pub fn pair(self) -> u64 {
        self.pair
    }

    #[must_use]
    pub fn value(self) -> Option<ShortcutChord> {
        self.value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feedback {
    Refused,
    Cancelled,
    ListenerUnavailable,
    SaveFailed,
    Practiced(Practiced),
}

/// We have a listener, or we must not proceed with the requested route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listener {
    Ready,
    Unavailable,
}

#[derive(Debug, Default)]
enum Stage {
    #[default]
    Idle,
    Capture(u64),
    Candidate(u64, ShortcutChord),
    Practice(u64),
    Check(u64, Option<ShortcutChord>),
    Writing(Write),
    Blocked,
    /// The pair is gone; the chord it last confirmed is still heard, for a failed link's line.
    Offline,
}

/// A Settings reply alone is never a native input lease.
#[derive(Debug)]
pub struct Binding {
    /// The saved chord, or the default, kept while an edit or a lost pair suspends it.
    named: ShortcutChord,
    committed: Option<(u64, ShortcutView)>,
    stage: Stage,
    serial: u64,
    checked: bool,
    unconfirmed: bool,
    feedback: Option<Feedback>,
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            named: super::DEFAULT,
            committed: None,
            stage: Stage::Idle,
            serial: 0,
            checked: false,
            unconfirmed: false,
            feedback: None,
        }
    }
}

impl Binding {
    /// A view from the currently paired Settings stream. The shortcut's own write settles
    /// separately; an unrelated view cannot resolve it.
    pub fn authoritative(&mut self, pair: u64, view: ShortcutView) {
        let view = platform_view(view, LAST_FUNCTION);
        if self.committed == Some((pair, view))
            || self.committed.is_some_and(|(old, _)| old > pair)
            || matches!(self.stage, Stage::Writing(write) if write.pair == pair)
        {
            return;
        }
        self.commit(pair, view);
        self.unconfirmed = false;
        self.move_to(Stage::Idle, None);
    }

    /// The pair is gone, and any edit with it. The chord it last confirmed stays the live route;
    /// one that couldn't be heard, or that no pair ever named, stays off.
    pub fn disconnected(&mut self) {
        let heard = self.named().is_some();
        if self.committed.take().is_some() {
            let stage = if heard { Stage::Offline } else { Stage::Idle };
            self.move_to(stage, None);
        }
    }

    /// Nothing is heard any more: the shell quits, or its profile is being erased.
    pub fn close(&mut self) {
        if self.committed.take().is_some() || matches!(self.stage, Stage::Offline) {
            self.move_to(Stage::Idle, None);
        }
    }

    #[must_use]
    pub fn stored(&self) -> Option<ShortcutView> {
        self.committed.map(|(_, view)| view)
    }

    /// The chord that talks and opens Chat, for every hint that names it. An edit or a lost pair
    /// keeps it, and there is none while no chord can be heard.
    #[must_use]
    pub fn named(&self) -> Option<ShortcutChord> {
        let off = matches!(self.stage, Stage::Blocked)
            || self.unconfirmed
            || self.stored() == Some(ShortcutView::Unverified);
        (!off).then_some(self.named)
    }

    #[must_use]
    pub fn feedback(&self) -> Option<Feedback> {
        self.feedback
    }

    #[must_use]
    pub fn candidate(&self) -> Option<ShortcutChord> {
        match self.stage {
            Stage::Candidate(_, chord) => Some(chord),
            _ => None,
        }
    }

    #[must_use]
    pub fn saving(&self) -> bool {
        matches!(self.stage, Stage::Check(..) | Stage::Writing(_))
    }

    #[must_use]
    pub fn route(&self) -> Route {
        let live = |chord| match chord {
            Some(super::DEFAULT) => Target::Default,
            Some(chord) => Target::Custom(chord),
            None => Target::Off,
        };
        let target = match self.stage {
            Stage::Idle if !self.unconfirmed => live(self.chord()),
            Stage::Offline => live(Some(self.named)),
            Stage::Capture(owner) => Target::Capture(owner),
            Stage::Practice(owner) => self
                .chord()
                .map_or(Target::Off, |chord| Target::Practice(owner, chord)),
            Stage::Check(owner, value) => Target::Check(owner, value.unwrap_or(super::DEFAULT)),
            Stage::Idle | Stage::Candidate(..) | Stage::Writing(_) | Stage::Blocked => Target::Off,
        };
        Route {
            serial: self.serial,
            target,
        }
    }

    /// Check both the producer's stamp and the permission at the actual consumer.
    #[must_use]
    pub fn current(&self, serial: u64, target: Target) -> bool {
        self.checked && self.route() == (Route { serial, target })
    }

    /// Whether the live route `serial` is the current one, its listener checked it, and the pair's
    /// own settings named its chord, so it may start something. A lost pair's chord never may.
    #[must_use]
    pub fn live(&self, serial: u64) -> bool {
        let named = self.committed.is_some();
        named && self.checked && serial == self.serial && self.route().target.live()
    }

    pub fn act(&mut self, owner: u64, action: Action) {
        if matches!(self.stored(), None | Some(ShortcutView::Unverified))
            || matches!(self.stage, Stage::Writing(_))
        {
            return;
        }
        let stage = match (&self.stage, action) {
            (Stage::Candidate(current, chord), Action::Save) if *current == owner => {
                Stage::Check(owner, (*chord != super::DEFAULT).then_some(*chord))
            }
            (
                Stage::Capture(current)
                | Stage::Candidate(current, _)
                | Stage::Practice(current)
                | Stage::Check(current, _),
                Action::Leave,
            ) if *current == owner => Stage::Idle,
            (Stage::Idle | Stage::Blocked | Stage::Candidate(..), Action::Capture)
                if self.chord().is_some() =>
            {
                Stage::Capture(owner)
            }
            (Stage::Idle | Stage::Blocked, Action::Try) if self.chord().is_some() => {
                Stage::Practice(owner)
            }
            (Stage::Idle | Stage::Blocked | Stage::Candidate(..), Action::Restore) => {
                Stage::Check(owner, None)
            }
            _ => return,
        };
        self.move_to(stage, None);
    }

    /// Accepts only a command from the route that rendered it. Owner-scoped cleanup
    /// must still end that owner's attempt if its candidate arrived before the cleanup.
    pub fn act_from(&mut self, serial: u64, owner: u64, action: Action) {
        if serial == self.serial || action == Action::Leave {
            self.act(owner, action);
        }
    }

    /// Only the current listener may settle an installation or live-route loss.
    #[must_use]
    pub fn checked(&mut self, serial: u64, listener: Listener) -> Option<Write> {
        if serial != self.serial || self.route().target == Target::Off {
            return None;
        }
        if listener == Listener::Unavailable {
            let feedback = if self.route().target.live() {
                self.feedback.or(Some(Feedback::ListenerUnavailable))
            } else {
                Some(Feedback::ListenerUnavailable)
            };
            self.move_to(Stage::Blocked, feedback);
        } else if let Stage::Check(_, value) = self.stage {
            let write = Write {
                serial: serial + 1,
                pair: self.committed?.0,
                value,
            };
            self.move_to(Stage::Writing(write), None);
            return Some(write);
        } else {
            self.checked = true;
        }
        None
    }

    pub fn captured(&mut self, serial: u64, outcome: Outcome) {
        let Stage::Capture(owner) = self.stage else {
            return;
        };
        if !self.current(serial, Target::Capture(owner)) {
            return;
        }
        let (stage, feedback) = match outcome {
            Outcome::Accepted(chord) => (Stage::Candidate(owner, chord), None),
            Outcome::Refused => (Stage::Idle, Some(Feedback::Refused)),
            Outcome::Cancelled => (Stage::Idle, Some(Feedback::Cancelled)),
        };
        self.move_to(stage, feedback);
    }

    pub fn practiced(&mut self, serial: u64, outcome: Practiced) {
        let Target::Practice(owner, chord) = self.route().target else {
            return;
        };
        if self.current(serial, Target::Practice(owner, chord)) {
            let feedback = Some(Feedback::Practiced(outcome));
            if outcome == Practiced::HoldDetected {
                self.feedback = feedback;
            } else {
                self.move_to(Stage::Idle, feedback);
            }
        }
    }

    /// An enqueue failure has no authoritative reply. Leave input suspended for an explicit
    /// retry or a fresh pair.
    pub fn not_sent(&mut self, write: Write) {
        if matches!(self.stage, Stage::Writing(pending) if pending == write) {
            self.unconfirmed = true;
            self.move_to(Stage::Blocked, Some(Feedback::SaveFailed));
        }
    }

    /// Accepts only the queued write's own answer on its own pair. A failed write can rebind
    /// the old shortcut only when this answer explicitly confirms that value.
    pub fn saved(&mut self, pair: u64, write: Write, answer: Result<ShortcutView, ShortcutView>) {
        if pair != write.pair || !matches!(self.stage, Stage::Writing(pending) if pending == write)
        {
            return;
        }
        let failed = answer.is_err();
        let view = match answer {
            Ok(view) | Err(view) => platform_view(view, LAST_FUNCTION),
        };
        let expected = if failed {
            self.stored().unwrap_or(ShortcutView::Unverified)
        } else {
            write
                .value
                .map_or(ShortcutView::Default, ShortcutView::Custom)
        };
        self.commit(pair, view);
        self.unconfirmed = view == ShortcutView::Unverified || expected != view;
        self.move_to(
            if self.unconfirmed {
                Stage::Blocked
            } else {
                Stage::Idle
            },
            (failed || expected != view).then_some(Feedback::SaveFailed),
        );
    }

    fn chord(&self) -> Option<ShortcutChord> {
        match self.stored()? {
            ShortcutView::Default | ShortcutView::Invalid => Some(super::DEFAULT),
            ShortcutView::Custom(chord) => Some(chord),
            ShortcutView::Unverified => None,
        }
    }

    fn commit(&mut self, pair: u64, view: ShortcutView) {
        self.committed = Some((pair, view));
        self.named = self.chord().unwrap_or(self.named);
    }

    fn move_to(&mut self, stage: Stage, feedback: Option<Feedback>) {
        self.serial += 1;
        self.checked = false;
        self.stage = stage;
        self.feedback = feedback;
    }
}

/// `view` as this platform reads it: a custom chord equal to its default, as a profile from before
/// the default changed may hold, is the default, heard outside Settings like it. One whose function
/// key is past `last`, as a profile from another system may hold, can't be pressed here.
fn platform_view(view: ShortcutView, last: u8) -> ShortcutView {
    match view {
        ShortcutView::Custom(chord) if chord == super::DEFAULT => ShortcutView::Default,
        ShortcutView::Custom(chord) if chord.function().is_some_and(|n| n > last) => {
            ShortcutView::Invalid
        }
        view => view,
    }
}

#[cfg(test)]
#[path = "binding_tests.rs"]
mod tests;
