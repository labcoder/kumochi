//! Which window the carried Kumo would be dropped on, decided on the UI thread, where the pointer and
//! the windows' watches live. The pump hears only what came of it. How it works:
//! docs/development/kumo.md, "The label".

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Instant;

use kumochi_shell_core::platform::host::{HostChange, HostFacts, HostId, Label, WatchGen};
use kumochi_shell_core::presence::carry::{Candidates, Event, Sample};
use kumochi_shell_core::presence::drag::Generation;
use kumochi_shell_core::presence::perch::seat_target;

/// Other apps' windows, as the system has them.
pub(crate) trait Hosts: Clone {
    /// Its drop ends the watch.
    type Watch;

    fn at(&self, point: [i32; 2]) -> Option<HostFacts>;

    /// Watches `id` under `w`, each change going to `heard`; none when it can't.
    fn watch(&self, id: HostId, w: WatchGen, heard: &Notices) -> Option<Self::Watch>;
}

/// What the watches told and nobody has read yet. A watch can speak up inside any native call, so
/// it only ever adds here.
#[derive(Clone, Default)]
pub(crate) struct Notices(Rc<RefCell<Vec<(WatchGen, HostChange)>>>);

impl Notices {
    pub(crate) fn tell(&self, watch: WatchGen, change: HostChange) {
        self.0.borrow_mut().push((watch, change));
    }

    fn waiting(&self) -> bool {
        !self.0.borrow().is_empty()
    }

    fn take(&self) -> Vec<(WatchGen, HostChange)> {
        self.0.take()
    }
}

/// The window the carried Kumo would be dropped on, for the label to name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) watch: WatchGen,
    pub(crate) label: Label,
}

/// The label is screen text: only its length shows.
impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let units = self.label.units().len();
        write!(f, "Offer({:?}, {units} units)", self.watch)
    }
}

/// The pull under way.
struct Carry<W> {
    stamp: u64,
    at: [i32; 2],
    watch: Option<(WatchGen, W)>,
    offer: Option<Offer>,
}

pub(crate) struct Perch<H: Hosts> {
    hosts: H,
    notices: Notices,
    /// One for the whole process, so no watch's generation is ever used twice.
    candidates: Candidates,
    carry: Option<Carry<H::Watch>>,
}

impl<H: Hosts> Perch<H> {
    pub(crate) fn new(hosts: H, notices: Notices) -> Self {
        Self {
            hosts,
            notices,
            candidates: Candidates::default(),
            carry: None,
        }
    }

    /// The pull under way.
    pub(crate) fn carried(&self) -> Option<u64> {
        self.carry.as_ref().map(|carry| carry.stamp)
    }

    /// Whether a watch told something nobody has read yet.
    pub(crate) fn waiting(&self) -> bool {
        self.notices.waiting()
    }

    /// The pull `stamp` moved to `at`; whether what it offers changed.
    pub(crate) fn moved(&mut self, stamp: u64, at: [i32; 2], now: Instant) -> bool {
        match &mut self.carry {
            Some(carry) if carry.stamp == stamp => carry.at = at,
            carry => {
                *carry = Some(Carry {
                    stamp,
                    at,
                    watch: None,
                    offer: None,
                });
            }
        }
        self.sample(now)
    }

    /// The window the pull under way would drop him on.
    pub(crate) fn offer(&self) -> Option<Offer> {
        self.carry.as_ref()?.offer
    }

    /// Reads again under a still pointer when a watch spoke up or a move was held back; whether
    /// the offer changed. For the held button's own checks.
    pub(crate) fn sample(&mut self, now: Instant) -> bool {
        self.drain();
        let Some(carry) = &mut self.carry else {
            return false;
        };
        let hosts = self.hosts.clone();
        let sample = self
            .candidates
            .sample(Generation::new(carry.stamp), carry.at, now, |point| {
                seat_target(&hosts.at(point)?, point)
            });
        let before = carry.offer;
        let watching = self.candidates.watching();
        // The system keeps few watches at once, so the old one goes before the next begins.
        if carry.watch.as_ref().map(|(w, _)| *w) != watching {
            (carry.watch, carry.offer) = (None, None);
        }
        match sample {
            Sample::Arm(id, w, label) => match hosts.watch(id, w, &self.notices) {
                Some(watch) => {
                    carry.watch = Some((w, watch));
                    carry.offer = Some(Offer { watch: w, label });
                }
                None => self.candidates.watch_failed(w),
            },
            Sample::Retitle(label) => {
                if let Some(offer) = &mut carry.offer {
                    offer.label = label;
                }
            }
            Sample::Same => {}
        }
        carry.offer != before
    }

    /// The pull `stamp` ended.
    pub(crate) fn ended(&mut self, stamp: u64) {
        if self.carry.take_if(|carry| carry.stamp == stamp).is_some()
            && self.candidates.carries(Generation::new(stamp))
        {
            self.candidates.end();
        }
    }

    /// Ends the pull with its watch.
    pub(crate) fn quit(&mut self) {
        self.candidates.end();
        self.carry = None;
    }

    fn drain(&mut self) {
        for (watch, change) in self.notices.take() {
            self.candidates.event(Event::HostChanged { watch, change });
        }
    }
}

#[cfg(test)]
#[path = "perch_tests.rs"]
pub(super) mod tests;
