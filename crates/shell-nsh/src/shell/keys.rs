//! The dock's keys and the shortcut editor, as the pump follows them.

use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, GestureId};
use kumochi_shell_core::input::shortcut::binding::Listener;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::wanted::Event as SurfaceEvent;

use super::{KeyEffect, Next, Owed, Shell};
use crate::platform::EscapeSource;
use crate::platform::shortcut::{
    Event as ShortcutEvent, Lease as ShortcutLease, Section as ShortcutSection,
};

/// The dock's keys as the pump follows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct KeysRole {
    /// The newest keys heard from; an older one's effects are stale.
    pub(super) stamp: u64,
    /// Its hold whose keys are down.
    pub(super) current: Option<GestureId>,
    pub(super) state: KeysState,
}

impl KeysRole {
    /// Whether the keys can still be heard: anything else is final.
    pub(super) fn heard(&self) -> bool {
        self.state == KeysState::Armed
    }
}

/// Whether the dock's keys are heard, and if not, why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::platform) enum KeysState {
    #[default]
    Armed,
    /// The build's report doesn't wire the keys: nothing failed, there's no shortcut yet.
    Unwired,
    /// Wired, but refused or lost.
    Lost(KeysLoss),
}

/// Why wired keys can't be heard: a permission the user can still grant, or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeysLoss {
    /// The system's permission to hear the keyboard isn't granted, or was taken back.
    NotGranted,
    /// The keys couldn't be made, or stopped and couldn't start again.
    Failed,
}

impl Shell {
    /// An effect from the `stamp`th keys made: newer keys start over, and an older one's
    /// is dropped. This is the keys' role, which hold's keys are down; the hold and its peek are
    /// the hold owner's (`hold.rs`), and its end's capture is refused.
    pub(super) fn keyed(&mut self, stamp: u64, effect: KeyEffect, now: Instant) {
        let failed = match effect {
            KeyEffect::Escape(_) | KeyEffect::EscapeRefused(_) => self.plain_escape.failed,
            _ => !self.keys.heard(),
        };
        if failed || stamp < self.keys.stamp {
            return;
        }
        if stamp > self.keys.stamp {
            self.keys = KeysRole {
                stamp,
                state: self.keys.state,
                ..KeysRole::default()
            };
            // Newer keys register a plain Esc of their own, not refused yet, where it is theirs.
            if self.plain_escape.source == EscapeSource::Keys {
                self.plain_escape.refused = false;
            }
        }
        match effect {
            KeyEffect::OpenInput => self.surface(SurfaceEvent::DoubleTap, now),
            // A stopped link has no session to check the lease against; the press shows its line.
            KeyEffect::CheckedOpen(_) if self.link_stopped() => {
                self.surface(SurfaceEvent::DoubleTap, now);
            }
            KeyEffect::CheckedOpen(serial) if self.shortcut_current(serial) => {
                self.surface_from_shortcut(SurfaceEvent::DoubleTap, now, Some(serial));
            }
            KeyEffect::Recognized(gesture) => self.keys.current = Some(gesture),
            KeyEffect::CheckedHold(serial, gesture) if self.shortcut_current(serial) => {
                self.keys.current = Some(gesture);
            }
            KeyEffect::Ended(gesture) if self.keys.current == Some(gesture) => {
                self.keys.current = None;
            }
            KeyEffect::Escape(_) | KeyEffect::EscapeRefused(_) => self.plain_escaped(effect, now),
            KeyEffect::HoldUnheard if self.link_stopped() => self.show_stopped(now),
            KeyEffect::Ended(_)
            | KeyEffect::CheckedOpen(_)
            | KeyEffect::CheckedHold(..)
            | KeyEffect::HoldUnheard => {}
        }
    }

    pub(super) fn shortcut_current(&self, lease: ShortcutLease) -> bool {
        lease.current()
            && self.session.as_ref().is_some_and(Session::open)
            && self.prefs.shortcut.live(lease.serial)
    }

    pub(super) fn shortcut_heard(&mut self, event: ShortcutEvent) {
        if self.inert() {
            return;
        }
        match event {
            ShortcutEvent::Act {
                owner,
                serial,
                action,
            } => self.prefs.shortcut.act_from(serial, owner, action),
            ShortcutEvent::Checked(serial, available) => {
                let (link, session) = (&self.link, self.session.as_ref());
                self.prefs.check_shortcut(serial, available, |pair, op| {
                    session.is_some_and(|session| {
                        session.generation() == pair
                            && link.send_control(session, ControlToBrain::Settings(op))
                    })
                });
            }
            ShortcutEvent::Captured(serial, outcome) => {
                self.prefs.shortcut.captured(serial, outcome);
            }
            ShortcutEvent::Practiced(serial, outcome) => {
                self.prefs.shortcut.practiced(serial, outcome);
            }
        }
    }

    pub(super) fn publish_shortcut(&mut self) {
        if self.inert() || self.quitting_or_restarting() {
            self.prefs.shortcut.close();
        } else if !self.keys.heard() && self.prefs.shortcut.route().target.live() {
            let serial = self.prefs.shortcut.route().serial;
            self.prefs
                .check_shortcut(serial, Listener::Unavailable, |_, _| false);
        }
        let section = ShortcutSection::project(&self.prefs.shortcut, self.keys.state)
            .voicing(self.voice_over)
            .talking(self.prefs.hold_to_talk_notice(self.voice_models))
            .granting(self.grants.row(kumochi_shell_core::grants::Grant::Keys));
        if section != self.shortcut {
            if section.route != self.shortcut.route {
                ShortcutLease::retire(self.shortcut.route.serial);
            }
            self.shortcut = section;
            self.owed.push(Owed::Next(Next::Shortcut(section)));
        }
    }
}
