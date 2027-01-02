//! Following another app's window through the system's window list, as pure rules over the samples
//! a platform takes: which window, when to look next, and what the helper is told. Every look
//! reads the process's windows: to find a window or replace a lost one, both bounded, and to
//! follow the one it found, slowly while it's still. It tells only changes, hides the helper while
//! another of the process's windows lies over the followed one, and ends on the window, not on
//! its process.

use std::time::{Duration, Instant};

use super::place::Area;

/// One window of the followed process as the system lists it. No title and no owner name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub id: u32,
    pub layer: i32,
    pub bounds: Area,
    /// Ordered in: not that it's unobscured, nor on the right pane.
    pub on_screen: bool,
}

/// What the process's windows are read for next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// A window to follow.
    Scan,
    /// That one window, if it's still listed, and any other lying over it.
    Window(u32),
}

/// What the helper is told: where the window is, or nowhere to show; or that the window is gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Told {
    Anchor(Option<Area>),
    Gone,
}

/// Scans while the window isn't found yet: at most this many, this far apart.
pub const FIND_SCANS: u8 = 30;
pub const FIND_EVERY: Duration = Duration::from_millis(100);
/// Scans for a replacement once the window is lost: at most this many, this far apart.
pub const REPLACE_SCANS: u8 = 3;
pub const REPLACE_EVERY: Duration = Duration::from_millis(500);
/// Looks at a still window, and at one whose frame changed within `MOVING_FOR`.
pub const STILL_EVERY: Duration = Duration::from_millis(200);
pub const MOVING_EVERY: Duration = Duration::from_millis(33);
pub const MOVING_FOR: Duration = Duration::from_millis(300);
/// How long a frame stays still before the helper first shows over it.
pub const SETTLE: Duration = Duration::from_millis(120);
/// While the helper shows, the grant is read at most this often.
pub const READ_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug)]
enum Stage {
    Finding {
        scans: u8,
    },
    Tracking {
        id: u32,
        frame: Option<Area>,
        changed: Instant,
        shown: bool,
    },
    Replacing {
        scans: u8,
    },
    /// Never found within the bound; a new follow starts with the next Show.
    Abandoned,
    Gone,
}

/// One window being followed, from the open of its pane until it's gone.
#[derive(Debug)]
pub struct Follow {
    stage: Stage,
    /// When to look next; none while the followed app isn't in front, or after the end.
    at: Option<Instant>,
    /// Whether the followed app is in front: only then does the helper show over its window.
    front: bool,
    told: Option<Area>,
    /// Whether the helper said it shows where it was last told.
    visible: bool,
    /// Reduce Motion: the helper hides while the window moves and returns once it's still.
    still_only: bool,
    /// When the grant was last due a read.
    read: Option<Instant>,
}

impl Follow {
    /// Starts finding the window, with a scan now.
    pub fn new(now: Instant) -> Self {
        Self {
            stage: Stage::Finding { scans: 0 },
            at: Some(now),
            front: true,
            told: None,
            visible: false,
            still_only: false,
            read: None,
        }
    }

    /// The link opened again for Show System Settings, with System Settings in `front` or not: a
    /// window never found is looked for again, and unless the helper already shows, the window is
    /// taken up afresh, so a placement refused or out of room is offered once more.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "in front or behind is one yes or no"
    )]
    pub fn show(&mut self, now: Instant, front: bool) -> Option<Told> {
        match self.stage {
            Stage::Gone => None,
            _ if self.visible && front => None,
            Stage::Abandoned => {
                *self = Self {
                    still_only: self.still_only,
                    ..Self::new(now)
                };
                self.pause(now, front)
            }
            _ => self.pause(now, front),
        }
    }

    /// The followed app as the workspace says it is now, in `front` or not, and whether the screen
    /// may have changed under it: a Space change or a wake. Only a change or a fresh look moves
    /// the follow, so a word that repeats what was seen tells nothing.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "two yes or no answers the workspace gives"
    )]
    pub fn seen(&mut self, now: Instant, front: bool, fresh: bool) -> Option<Told> {
        if front == self.front && !fresh {
            return None;
        }
        self.pause(now, front)
    }

    /// System Settings quit: the window is gone with it, whatever was being looked for.
    pub fn ended(&mut self) -> Option<Told> {
        if matches!(self.stage, Stage::Gone) {
            return None;
        }
        self.stage = Stage::Gone;
        self.at = None;
        self.told = None;
        self.visible = false;
        Some(Told::Gone)
    }

    /// The helper shows where it was told, or doesn't: no room, a refused open, or hidden. The
    /// looks go on either way, so a window that changes is told again, and a helper that lost its
    /// room gets it back with the window's.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "what the helper says is one yes or no"
    )]
    pub fn visible(&mut self, shows: bool) {
        self.visible = shows && self.told.is_some();
    }

    /// Reduce Motion on or off, from now.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the system's preference is one yes or no"
    )]
    pub fn reduce_motion(&mut self, on: bool) {
        self.still_only = on;
    }

    /// Whether the grant is due a read: only while the helper shows, at most every `READ_EVERY`.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.visible
            && self.told.is_some()
            && self
                .read
                .is_none_or(|read| now.duration_since(read) >= READ_EVERY);
        if due {
            self.read = Some(now);
        }
        due
    }

    /// When to look next and at what; none while nothing is scheduled.
    pub fn next(&self) -> Option<(Instant, Look)> {
        let look = match self.stage {
            Stage::Finding { .. } | Stage::Replacing { .. } => Look::Scan,
            Stage::Tracking { id, .. } => Look::Window(id),
            Stage::Abandoned | Stage::Gone => return None,
        };
        self.at.map(|at| (at, look))
    }

    /// A scan's answer: the process's windows, or none when the list is unavailable.
    pub fn scanned(&mut self, now: Instant, windows: Option<&[Window]>) -> Option<Told> {
        let found = windows.and_then(pick);
        match (self.stage, found) {
            (Stage::Finding { .. } | Stage::Replacing { .. }, Some(window)) => {
                self.stage = Stage::Tracking {
                    id: window.id,
                    frame: None,
                    changed: now,
                    shown: false,
                };
                self.looked(now, windows)
            }
            (Stage::Finding { scans }, None) => {
                self.missed(
                    now,
                    scans,
                    FIND_SCANS,
                    FIND_EVERY,
                    Stage::Abandoned,
                    |scans| Stage::Finding { scans },
                );
                None
            }
            (Stage::Replacing { scans }, None) => {
                self.missed(
                    now,
                    scans,
                    REPLACE_SCANS,
                    REPLACE_EVERY,
                    Stage::Gone,
                    |scans| Stage::Replacing { scans },
                );
                matches!(self.stage, Stage::Gone).then_some(Told::Gone)
            }
            _ => None,
        }
    }

    /// A look's answer: the process's windows, or none when the list is unavailable. The followed
    /// one is lost when it's no longer among them. Another ordered-in normal-layer window lying
    /// over it, as a sheet of its own does, hides the helper; the looks go on, slowly, and the
    /// helper waits for the window to settle once the other is gone. The list gives no window's
    /// kind, so a second window counts by where it lies: over the followed one or beside it.
    pub fn looked(&mut self, now: Instant, windows: Option<&[Window]>) -> Option<Told> {
        let Stage::Tracking {
            id,
            frame,
            changed,
            shown,
        } = self.stage
        else {
            return None;
        };
        let all = windows.unwrap_or_default();
        let followed = |w: &&Window| w.id == id && w.layer == 0 && w.bounds.is_finite();
        let Some(&window) = all.iter().find(followed) else {
            self.stage = Stage::Replacing { scans: 0 };
            self.at = Some(now);
            return self.tell(None);
        };
        let covered = all.iter().any(|other| {
            other.id != id
                && other.layer == 0
                && other.on_screen
                && other.bounds.overlap(window.bounds) > 0.0
        });
        if !window.on_screen || !self.front || covered {
            // Only a covered window is looked at still, for the other one going.
            self.at = (window.on_screen && self.front).then_some(now + STILL_EVERY);
            self.stage = Stage::Tracking {
                id,
                frame: None,
                changed: now,
                shown: false,
            };
            return self.tell(None);
        }
        let changed = if frame == Some(window.bounds) {
            changed
        } else {
            now
        };
        let settled = now.duration_since(changed) >= SETTLE;
        let shown = settled || (shown && !self.still_only);
        self.stage = Stage::Tracking {
            id,
            frame: Some(window.bounds),
            changed,
            shown,
        };
        let moving = now.duration_since(changed) < MOVING_FOR;
        self.at = Some(now + if moving { MOVING_EVERY } else { STILL_EVERY });
        self.tell(shown.then_some(window.bounds))
    }

    /// The followed app is in front again, or a wake asks for a fresh look: it looks now, and the
    /// helper waits for the window to settle once more.
    pub fn front(&mut self, now: Instant) -> Option<Told> {
        self.pause(now, true)
    }

    /// The followed app stopped being in front: another app came forward, a Space changed, or the
    /// Mac slept. The helper hides until [`Follow::front`]. A followed window is looked at once
    /// more, so one closed just before is still found lost; a window found meanwhile, then or by
    /// a lost window's bounded scans, is kept but not shown.
    pub fn behind(&mut self, now: Instant) -> Option<Told> {
        self.pause(now, false)
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "in front or behind is one yes or no"
    )]
    fn pause(&mut self, now: Instant, front: bool) -> Option<Told> {
        if matches!(self.stage, Stage::Abandoned | Stage::Gone) {
            return None;
        }
        self.front = front;
        match self.stage {
            // A lost window's bounded scans go on wherever the app is, so its end is always told.
            Stage::Replacing { .. } => {}
            Stage::Tracking { id, .. } => {
                self.stage = Stage::Tracking {
                    id,
                    frame: None,
                    changed: now,
                    shown: false,
                };
                self.at = Some(now);
            }
            _ => self.at = front.then_some(now),
        }
        self.tell(None)
    }

    /// A scan found nothing: scans again until `limit` scans in all, then `after`.
    fn missed(
        &mut self,
        now: Instant,
        scans: u8,
        limit: u8,
        every: Duration,
        after: Stage,
        again: fn(u8) -> Stage,
    ) {
        let scans = scans.saturating_add(1);
        if scans >= limit {
            self.stage = after;
            self.at = None;
        } else {
            self.stage = again(scans);
            self.at = Some(now + every);
        }
    }

    /// Tells `anchor` if it isn't what was told last.
    fn tell(&mut self, anchor: Option<Area>) -> Option<Told> {
        (self.told != anchor).then(|| {
            self.told = anchor;
            self.visible = false;
            Told::Anchor(anchor)
        })
    }
}

/// The process's main window: the largest ordered-in window at the normal layer.
fn pick(windows: &[Window]) -> Option<Window> {
    windows
        .iter()
        .filter(|w| w.layer == 0 && w.on_screen && w.bounds.is_finite())
        .max_by(|a, b| {
            (a.bounds.width * a.bounds.height).total_cmp(&(b.bounds.width * b.bounds.height))
        })
        .copied()
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
