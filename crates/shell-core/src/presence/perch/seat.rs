//! Kumo sitting on another app's window. The seat takes over the watch the carry labelled, so no
//! change falls between the drop and the first look, and follows that one window until it goes
//! or he's called home. How it fits: docs/development/kumo.md, "The seat".

use super::caption::{WindowTarget, drop_target};
use super::place::{Spot, stand};
use crate::platform::host::{HostChange, HostFacts, HostId, WatchGen};
use crate::presence::kumo::Body;

/// The drop target `facts` describe under `point`, when Kumo has somewhere to stand on it.
pub fn seat_target(facts: &HostFacts, point: [i32; 2]) -> Option<WindowTarget> {
    drop_target(facts, point).filter(|_| matches!(stand(facts), Spot::At(_)))
}

/// What a fresh read of the window he sits on found.
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "one read lives on the stack for one look"
)]
pub enum Reading {
    /// He can show on it, if the facts have room.
    Seen(HostFacts),
    /// Nothing of him should show for now, but the window is still that window: others hide his
    /// place, it's on a space that isn't showing, or it straddles two display scales.
    Covered,
}

/// What a look at his window asks of Kumo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    /// Nothing changed.
    Stay,
    /// Show him here: the window moved, resized, changed display or came back into sight.
    Move(Body),
    /// Hide him and keep the seat.
    Covered,
    /// The seat is over: drop the watch and send him home.
    Home,
}

/// One Kumo on one window, under the watch he was dropped with.
#[derive(Debug)]
pub struct Seat {
    host: HostId,
    watch: WatchGen,
    /// Where he shows; `None` while covered.
    body: Option<Body>,
    /// Something changed since the last read.
    changed: bool,
    over: bool,
}

impl Seat {
    pub(crate) fn new(host: HostId, watch: WatchGen, body: Body) -> Self {
        Self {
            host,
            watch,
            body: Some(body),
            changed: false,
            over: false,
        }
    }

    pub fn host(&self) -> HostId {
        self.host
    }

    /// The generation whose watch the seat needs kept alive.
    pub fn watch(&self) -> WatchGen {
        self.watch
    }

    /// Where he shows, or `None` while covered.
    pub fn body(&self) -> Option<Body> {
        self.body
    }

    /// The window watched under `watch` changed. Another generation's change is ignored.
    pub fn host_changed(&mut self, watch: WatchGen, change: HostChange) {
        if watch == self.watch {
            self.changed = true;
            self.over |= change == HostChange::Gone;
        }
    }

    /// The dock opened, and there is only one Kumo. Final, like a window that went.
    pub fn call_home(&mut self) {
        self.over = true;
    }

    /// Answers every change since the last look at once. `read` runs at most once, and only when
    /// something changed and he isn't already on his way home; `None` is a window that's gone.
    pub fn look(&mut self, read: impl FnOnce(HostId) -> Option<Reading>) -> Answer {
        if self.over {
            return Answer::Home;
        }
        if !std::mem::take(&mut self.changed) {
            return Answer::Stay;
        }
        let spot = match read(self.host) {
            Some(Reading::Seen(facts)) if facts.id == self.host => stand(&facts),
            Some(Reading::Covered) => Spot::OffScreen,
            _ => Spot::Nowhere,
        };
        let body = match spot {
            Spot::At(body) => Some(body),
            Spot::OffScreen => None,
            Spot::Nowhere => {
                self.over = true;
                return Answer::Home;
            }
        };
        if body == self.body {
            return Answer::Stay;
        }
        self.body = body;
        body.map_or(Answer::Covered, Answer::Move)
    }
}

#[cfg(test)]
mod tests;
