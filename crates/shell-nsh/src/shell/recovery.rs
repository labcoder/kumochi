//! A failed link's Retry offer and recovery, and the dock that shows them.

use std::time::{Duration, Instant};

use kumochi_protocol::message::DockPosition;
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::presence::dock::Shown;

use super::{Act, DockGeometry, Next, Owed, Post, Shell};

/// How long a held recovery waits for a dock the system hid to show again: a display change's
/// burst of notices, and the one `Place` asked back, with room to spare.
// shortcut: a budget, not a measured bound: no display change has been timed; time a hotplug on
// the Mac before relying on this number.
pub(super) const PLACED_BACK_BY: Duration = Duration::from_secs(10);

/// The tray's Retry while the link has failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Offer {
    None,
    /// A cold start's stopped link waits for the dock's placement to ask the tray.
    Placing,
    /// Asked of the tray, which answers by `ANSWER`.
    Asked(u64),
    /// The tray shows it, so the shell waits for the user.
    Shown(u64),
    /// Picked: the link tries again, and another pick does nothing.
    Retrying,
}

/// A failed link's recovery after its link's channel ended, as the reducer owns it: the pump keeps
/// serving while it's held and ends once it ends, at the quit's retire, the dock's loss or the
/// native route's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    Unheld,
    /// Held, with the instant a dock the system hid must show again by; none while it shows or
    /// is first placed.
    Held(Option<Instant>),
    Ended,
}

impl Recovery {
    pub(super) fn held(self) -> bool {
        matches!(self, Self::Held(_))
    }
}

impl Shell {
    /// The tray can't take the Retry offered or shown any more, so the shell quits.
    pub(super) fn lose_offer(&mut self) {
        if matches!(
            self.offer,
            Offer::Placing | Offer::Asked(_) | Offer::Shown(_)
        ) {
            let quit = self.ask_quit();
            self.owed.extend(quit.map(Owed::Act));
        }
    }

    pub(super) fn link_stopped(&self) -> bool {
        matches!(
            self.linked,
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy
        )
    }

    /// Asks the tray to offer Retry, under a fresh id.
    pub(super) fn ask_offer(&mut self) {
        self.offers += 1;
        self.offer = Offer::Asked(self.offers);
        self.owed.push(Owed::Next(Next::Offer(Some(self.offers))));
    }

    /// A cold start's link stopped before settings said where the dock goes: the bound or
    /// binding dock, never placed, goes to its default place to offer Retry there. One whose
    /// placement already failed can't, and the shell quits as before.
    pub(super) fn place_for_retry(&mut self) -> bool {
        if self.asked.is_none() || self.dock.settled() || self.placing.shown() != Shown::Hidden {
            return false;
        }
        self.offer = Offer::Placing;
        self.want_saved(Some(DockPosition::default()));
        true
    }

    /// A failed link's recovery, on a link that can't retry: shown where the dock is, or where a
    /// cold dock goes by default, with nothing offered. A dock that can't show it ends the shell.
    /// The recovery is held from here, so a terminal that comes before the link's end ends it too.
    pub(super) fn show_recovery(&mut self) -> Option<Act> {
        if matches!(self.placing.shown(), Shown::At(_)) {
            self.owed.push(Owed::Act(Act::Waiting));
        } else if !self.place_for_retry() {
            return self.ask_quit();
        }
        self.recovery = Recovery::Held(None);
        None
    }

    /// The link's channel ended: true while the shell holds the failed link's recovery, which the
    /// dock shows, is placed to show, or is waited for to show again, until the user quits. A
    /// terminal seen before, the dock's loss or the native route's end, already ended it.
    pub(super) fn link_ended(&self) -> bool {
        self.recovery.held()
    }

    /// The held recovery's dock is gone, or stayed hidden to its bound, so nothing shows it: the
    /// shell quits and the pump ends.
    pub(super) fn lose_recovery(&mut self) {
        if self.recovery.held() {
            self.recovery = Recovery::Ended;
            let quit = self.ask_quit();
            self.owed.extend(quit.map(Owed::Act));
        }
    }

    /// A held recovery's dock shows at `geometry`, or hid, at `now`. One the system hid is still
    /// bound, so it can still show before the deadline, by the place asked back or the next
    /// display change. A second hide doesn't extend the wait. Once due, even a placement quits.
    pub(super) fn recovery_placed(&mut self, geometry: Option<DockGeometry>, now: Instant) {
        match (self.recovery, geometry) {
            (Recovery::Held(Some(until)), _) if now >= until => self.lose_recovery(),
            (Recovery::Held(None), None) => {
                let until = now + PLACED_BACK_BY;
                self.recovery = Recovery::Held(Some(until));
                self.owed.push(Owed::Next(Next::Wake(until)));
            }
            (Recovery::Held(Some(_)), Some(_)) => self.recovery = Recovery::Held(None),
            _ => {}
        }
    }

    /// A tick at `now`, from the timer armed for `woke` if it is one: a held recovery's dock
    /// still hidden at its bound is lost. Its own wake told before the bound is asked for again.
    pub(super) fn recovery_ticked(&mut self, now: Instant, woke: Option<Instant>) {
        let Recovery::Held(Some(until)) = self.recovery else {
            return;
        };
        if now >= until {
            self.lose_recovery();
        } else if woke == Some(until) {
            self.owed.push(Owed::Next(Next::Wake(until)));
        }
    }

    /// The native route ended, so a held recovery has nothing left to show it.
    pub(super) fn natives_ended(&mut self) {
        if self.recovery.held() {
            self.recovery = Recovery::Ended;
        }
    }

    /// The dock placed for Retry offers it, if the link can retry; one that can't be placed ends
    /// the shell.
    pub(super) fn offer_where_placed(&mut self) {
        if self.offer != Offer::Placing {
            return;
        }
        match self.placing.shown() {
            Shown::At(_) if !self.link.retries() => {
                self.offer = Offer::None;
                self.owed.push(Owed::Act(Act::Waiting));
            }
            Shown::At(_) => self.ask_offer(),
            Shown::Uncertain => self.lose_offer(),
            Shown::Hidden if self.dock.settled() => self.lose_offer(),
            Shown::Hidden => {}
        }
    }

    /// Wants the dock at the saved `position`, if any.
    pub(super) fn want_saved(&mut self, position: Option<DockPosition>) {
        if let Some(post) =
            position.and_then(|position| self.settings(position.into(), Instant::now()))
        {
            self.owed.push(Owed::Next(Next::Post(post)));
        }
    }

    /// The binding's retire, for a pump that ends.
    pub(super) fn retire(&mut self) -> Option<Post> {
        let request = self.dock.retire()?;
        Some(self.post(request))
    }
}
