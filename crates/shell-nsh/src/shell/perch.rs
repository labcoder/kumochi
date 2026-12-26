//! Kumo's drop onto another app's window and his seat there, owned on the UI thread, where the
//! pointer, the windows' watches and his own window live. The pump hears only what came of it.
//! How it works: docs/development/kumo.md, "The seat".

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Instant;

use kumochi_shell_core::platform::host::{
    HostChange, HostFacts, HostId, Label, PhysicalRect, Reading, WatchGen,
};
use kumochi_shell_core::presence::carry::{self, Candidates, Event, Sample};
use kumochi_shell_core::presence::drag::Generation;
use kumochi_shell_core::presence::kumo::Body;
use kumochi_shell_core::presence::perch::{Answer, Seat, seat_target};

use super::seat::Perched;

/// Other apps' windows and his own, as the system has them.
pub(crate) trait Hosts: Clone {
    /// Its drop ends the watch.
    type Watch;

    fn at(&self, point: [i32; 2]) -> Option<HostFacts>;

    fn read(&self, id: HostId) -> Option<Reading>;

    /// Watches `id` under `w`, each change going to `heard`; none when it can't.
    fn watch(&self, id: HostId, w: WatchGen, heard: &Notices) -> Option<Self::Watch>;

    /// Moves his window to `frame`, where `scale` pixels make a point of the dock's display; whether
    /// it's there.
    fn place(&self, frame: [i32; 4], scale: f32) -> bool;

    /// Shows his window directly above `host`'s, or above everything; whether it's there.
    fn stand(&self, host: Option<HostId>) -> bool;

    fn hide(&self);

    /// Lets a press take him as `grip` has him sit, above that host and under his window, or none, and
    /// none by itself once his window is off the screen. Whether his window is still directly above its
    /// host and no press lands where he isn't: a grip that can't be had is no more than that.
    fn grip(&self, grip: Option<(HostId, Perched)>) -> bool;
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
    /// The work area that window is in, where the label has to be to be read.
    pub(crate) area: PhysicalRect,
    /// The DPI of that window's display.
    pub(crate) dpi: u32,
}

impl Offer {
    /// How many pixels make a point there.
    pub(crate) fn scale(&self) -> f64 {
        f64::from(self.dpi) / 96.0
    }
}

/// What a look at the seat asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Look {
    /// Nothing; `true` when his window belongs directly above the host's again.
    Stay(bool),
    /// Put his window around this body and directly above the host's.
    Move(Body),
    /// Hide his window and keep the seat.
    Covered,
    /// The seat is over.
    Home,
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
    /// The watch whose label is on screen: the only window a release may take.
    shown: Option<WatchGen>,
}

pub(crate) struct Perch<H: Hosts> {
    hosts: H,
    notices: Notices,
    /// One for the whole process, so no watch's generation is ever used twice.
    candidates: Candidates,
    carry: Option<Carry<H::Watch>>,
    seat: Option<(Seat, H::Watch)>,
    /// The pull that has him off his seat, which it can still give back.
    lifted: Option<u64>,
    /// Grows with everything that changes where he sits, so a place worked out before is told
    /// from one worked out since.
    revision: u64,
}

impl<H: Hosts> Perch<H> {
    pub(crate) fn new(hosts: H, notices: Notices) -> Self {
        Self {
            hosts,
            notices,
            candidates: Candidates::default(),
            carry: None,
            seat: None,
            lifted: None,
            revision: 0,
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The window he sits on, unless a pull has him off it.
    pub(crate) fn host(&self) -> Option<HostId> {
        let (seat, _) = self.seat.as_ref().filter(|_| self.lifted.is_none())?;
        Some(seat.host())
    }

    /// Where he sits on it; none while covered.
    pub(crate) fn body(&self) -> Option<Body> {
        self.seat.as_ref()?.0.body()
    }

    /// The pull under way.
    pub(crate) fn carried(&self) -> Option<u64> {
        self.carry.as_ref().map(|carry| carry.stamp)
    }

    /// Whether a watch told something nobody has read yet.
    pub(crate) fn waiting(&self) -> bool {
        self.notices.waiting()
    }

    /// Whether he has a seat, though a pull may have him off it.
    pub(crate) fn seated(&self) -> bool {
        self.seat.is_some()
    }

    /// Whether the pull `stamp` has him off his seat.
    pub(crate) fn has_lifted(&self, stamp: u64) -> bool {
        self.lifted == Some(stamp)
    }

    /// The pull `stamp`, pressed on him as he sat at `revision`, takes him off his seat, which is
    /// kept for as long as the pull may put him back. Whether he was still there to take.
    pub(crate) fn lift(&mut self, stamp: u64, revision: u64) -> bool {
        if self.host().is_none() || self.body().is_none() || self.revision != revision {
            return false;
        }
        self.lifted = Some(stamp);
        self.revision += 1;
        true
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
                    shown: None,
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
        let mut area = None;
        let sample = self
            .candidates
            .sample(Generation::new(carry.stamp), carry.at, now, |point| {
                let target = seat_target(&hosts.at(point)?, point)?;
                area = Some((target.work_area, target.monitor_dpi));
                Some(target)
            });
        let before = carry.offer;
        let watching = self.candidates.watching();
        // The system keeps few watches at once, so the old one goes before the next begins.
        if carry.watch.as_ref().map(|(w, _)| *w) != watching {
            (carry.watch, carry.offer, carry.shown) = (None, None, None);
        }
        match sample {
            Sample::Arm(id, w, label) => match hosts.watch(id, w, &self.notices).zip(area) {
                Some((watch, (area, dpi))) => {
                    carry.watch = Some((w, watch));
                    carry.offer = Some(Offer {
                        watch: w,
                        label,
                        area,
                        dpi,
                    });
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
        if let (Some(offer), Some(area)) = (&mut carry.offer, area) {
            (offer.area, offer.dpi) = area;
        }
        carry.offer != before
    }

    /// The label for `watch`, which one pull ever has, is on screen.
    pub(crate) fn shown(&mut self, watch: WatchGen) {
        if let Some(carry) = &mut self.carry
            && carry.offer.is_some_and(|offer| offer.watch == watch)
        {
            carry.shown = Some(watch);
        }
    }

    /// The pull `stamp` was let go at `at`: where he sits, or none and he goes home. Only the
    /// window the label named by then can take him, and the seat he was lifted from is over.
    pub(crate) fn released(&mut self, stamp: u64, at: [i32; 2]) -> Option<Body> {
        let landed = self.land(stamp, at);
        if self.lifted.take_if(|lifted| *lifted == stamp).is_some() && landed.is_none() {
            self.seat = None;
            self.revision += 1;
        }
        let (seat, watch) = landed?;
        let body = seat.body();
        self.seat = Some((seat, watch));
        self.revision += 1;
        body
    }

    fn land(&mut self, stamp: u64, at: [i32; 2]) -> Option<(Seat, H::Watch)> {
        let carry = self.carry.take_if(|carry| carry.stamp == stamp)?;
        let drag = Generation::new(stamp);
        let Some(named) = carry.shown else {
            self.over(drag);
            return None;
        };
        let hosts = self.hosts.clone();
        let mut seat = carry::land(
            self,
            drag,
            named,
            at,
            |perch| &mut perch.candidates,
            |point| hosts.at(point),
            Self::drain,
        )?;
        let (_, watch) = carry.watch.filter(|(w, _)| *w == seat.watch())?;
        // It may have changed while he landed: look before he first shows there.
        let answer = seat.look(|id| hosts.read(id));
        (!matches!(answer, Answer::Home | Answer::Covered)).then_some((seat, watch))
    }

    /// The pull `stamp` ended any other way, which chose nothing: he is back on the seat it took
    /// him from if that window still has room, else he goes home.
    pub(crate) fn cancelled(&mut self, stamp: u64) -> Look {
        if self.carry.take_if(|carry| carry.stamp == stamp).is_some() {
            self.over(Generation::new(stamp));
        }
        if self.lifted != Some(stamp) {
            return if self.seat.is_some() {
                Look::Stay(false)
            } else {
                Look::Home
            };
        }
        self.read();
        self.lifted = None;
        self.revision += 1;
        match &self.seat {
            Some((seat, _)) => seat.body().map_or(Look::Covered, Look::Move),
            None => Look::Home,
        }
    }

    /// Answers everything the watches told about his window since the last look. While a pull has
    /// him his seat is kept up to date and asks nothing: he is in the hand.
    pub(crate) fn look(&mut self) -> Look {
        let look = self.read();
        if self.lifted.is_some() {
            Look::Stay(false)
        } else {
            look
        }
    }

    fn read(&mut self) -> Look {
        self.drain();
        let Some((seat, _)) = &mut self.seat else {
            return Look::Stay(false);
        };
        let mut seen = false;
        let answer = seat.look(|id| {
            let reading = self.hosts.read(id);
            seen = matches!(reading, Some(Reading::Seen(_)));
            reading
        });
        let look = match answer {
            Answer::Stay => return Look::Stay(seen && seat.body().is_some()),
            Answer::Move(body) => Look::Move(body),
            Answer::Covered => Look::Covered,
            Answer::Home => {
                self.seat = None;
                Look::Home
            }
        };
        self.revision += 1;
        look
    }

    /// Reads his window again, told or not.
    pub(crate) fn look_again(&mut self) -> Look {
        if let Some((seat, _)) = &mut self.seat {
            seat.host_changed(seat.watch(), HostChange::Moved);
        }
        self.look()
    }

    /// The dock wants him, and there is only one of him.
    pub(crate) fn call_home(&mut self) -> Look {
        if let Some((seat, _)) = &mut self.seat {
            seat.call_home();
        }
        self.look()
    }

    /// Ends the pull and the seat with their watches.
    pub(crate) fn quit(&mut self) {
        self.candidates.end();
        (self.carry, self.seat, self.lifted) = (None, None, None);
        self.revision += 1;
    }

    fn over(&mut self, drag: Generation) {
        if self.candidates.carries(drag) {
            self.candidates.end();
        }
    }

    fn drain(&mut self) {
        for (watch, change) in self.notices.take() {
            self.candidates.event(Event::HostChanged { watch, change });
            if let Some((seat, _)) = &mut self.seat {
                seat.host_changed(watch, change);
            }
        }
    }
}

#[cfg(test)]
#[path = "perch_tests.rs"]
pub(super) mod tests;
