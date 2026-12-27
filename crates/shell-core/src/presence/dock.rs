//! The dock's placements as requests and receipts, beside its surface's binding: the presence
//! owner wants a position, one request is out at a time, and only the answer to that request says
//! where the dock is: a `Place`'s before its deadline, a `Hide`'s whenever it comes. It owns no
//! handle and does no I/O.

use std::time::{Duration, Instant};

use super::geometry::Position;
use super::surface::{Binding, Failure, Op, Outcome, Receipt, Request};

/// Where the dock is, as the answers so far confirm it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Hidden,
    At(Position),
    /// A request failed or went unanswered, so the dock may be wherever one asked.
    Uncertain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Deferred {
    Expired(Request),
    Ready(Op),
}

/// The dock's placements, owned by the presence owner beside its binding.
#[derive(Debug)]
pub struct Dock {
    /// How long each request waits for its answer.
    answer: Duration,
    /// The newest `Place` or `Hide` wanted and not yet asked.
    want: Option<Op>,
    /// The one request out, and when it's due: a `Hide`, an undo, is never due.
    out: Option<(Request, Option<Instant>)>,
    /// Readiness and expiry may arrive in either order. Together they allow one fresh move.
    deferred: Option<Deferred>,
    shown: Shown,
    /// The person's newest pick, until a move to it is answered.
    picked: Option<Position>,
    /// That move failed, until the dock reaches a place.
    failed: bool,
    /// The surface refused or went, or the shell quits: nothing more is asked.
    stopped: bool,
    /// A pull of Kumo holds the dock where it is: the newest want waits for its end.
    held: bool,
}

impl Dock {
    pub fn new(answer: Duration) -> Self {
        Self {
            answer,
            want: None,
            out: None,
            deferred: None,
            shown: Shown::Hidden,
            picked: None,
            failed: false,
            stopped: false,
            held: false,
        }
    }

    /// Keeps the dock where it is during Kumo's pull.
    pub fn hold(&mut self) {
        self.held = true;
    }

    /// Lets go of the dock and asks for the newest wanted place.
    pub fn release_hold(&mut self, binding: &mut Binding, now: Instant) -> Option<Request> {
        let let_go = std::mem::take(&mut self.held);
        let_go.then(|| self.send(binding, now)).flatten()
    }

    /// [`Self::want`] for a place the person picked: only such a move is told when it fails.
    pub fn pick(
        &mut self,
        position: Position,
        binding: &mut Binding,
        now: Instant,
    ) -> Option<Request> {
        // A stopped dock never moves again, so what failed stays said.
        self.failed &= self.stopped;
        self.picked = Some(position);
        self.want(position, binding, now)
    }

    /// Wants the dock at `position`: asked now unless a request is out, else on its answer.
    pub fn want(
        &mut self,
        position: Position,
        binding: &mut Binding,
        now: Instant,
    ) -> Option<Request> {
        self.deferred = None;
        self.want = Some(Op::Place(position));
        self.send(binding, now)
    }

    /// The adapter deferred `request` before moving anything. Keep its deadline unless it
    /// has already failed. Then only a fresh placement, behind the undo, may show the dock.
    pub fn resume(
        &mut self,
        request: Request,
        binding: &mut Binding,
        now: Instant,
    ) -> Option<Request> {
        let mut next = None;
        if let Some((out, Some(due))) = self.out
            && out == request
        {
            if now < due {
                self.out = None;
                self.want.get_or_insert(out.op);
                let resumed = self.send_by(binding, Some(due))?;
                self.deferred = Some(Deferred::Ready(resumed.op));
                return Some(resumed);
            }
            next = self.overdue(binding, now);
        }
        if self.deferred == Some(Deferred::Expired(request)) {
            self.deferred = Some(Deferred::Ready(request.op));
            return next.or_else(|| self.send(binding, now));
        }
        next
    }

    /// Takes `receipt` at `now`, after failing a `Place` due by then. Only the answer to the
    /// request out counts, once; a refusal or a gone window stops the dock. Then the newest want
    /// goes out, a bind's answer included.
    pub fn receipt(
        &mut self,
        receipt: Receipt,
        binding: &mut Binding,
        now: Instant,
    ) -> Option<Request> {
        if let Some(hide) = self.overdue(binding, now) {
            return Some(hide);
        }
        if let Some((request, _)) = self.out
            && request.id == receipt.id
            && request.surface == receipt.surface
        {
            self.out = None;
            if let Op::Place(position) = request.op {
                self.deferred = None;
                if receipt.outcome == Outcome::Done {
                    self.failed = false;
                    self.picked.take_if(|picked| *picked == position);
                } else {
                    self.missed(position);
                }
            }
            self.shown = match (receipt.outcome, request.op) {
                (Outcome::Done, Op::Place(position)) => Shown::At(position),
                (Outcome::Done, _) => Shown::Hidden,
                (Outcome::Failed(Failure::Refused | Failure::Gone), _) => {
                    // Nothing more is asked, so a pick still waiting has failed too.
                    self.failed |= self.picked.take().is_some();
                    self.stop();
                    Shown::Uncertain
                }
                (Outcome::Failed(_), _) => Shown::Uncertain,
            };
        }
        self.send(binding, now)
    }

    /// At or after its deadline the `Place` out has failed, for good, and the dock may be where
    /// it asked: a hide goes out behind it unless something newer is wanted. A `Hide` out waits
    /// for its answer or the surface's end.
    pub fn overdue(&mut self, binding: &mut Binding, now: Instant) -> Option<Request> {
        let due = self.due()?;
        if now < due {
            return None;
        }
        if let Some((
            request @ Request {
                op: Op::Place(position),
                ..
            },
            _,
        )) = self.out.take()
        {
            self.missed(position);
            if self.want.is_none() {
                self.deferred.get_or_insert(Deferred::Expired(request));
            }
        }
        self.shown = Shown::Uncertain;
        self.want.get_or_insert(Op::Hide);
        self.send(binding, now)
    }

    /// The surface is gone, or the shell quits and retires it: nothing is out or wanted, and
    /// nothing is asked again.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.want = None;
        self.out = None;
        self.deferred = None;
    }

    /// When the `Place` out is due.
    pub fn due(&self) -> Option<Instant> {
        self.out.and_then(|(_, due)| due)
    }

    pub fn shown(&self) -> Shown {
        self.shown
    }

    /// Whether the person's newest pick didn't go through, until the dock reaches a place.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// A release from the saved place is current only while no newer placement owns it.
    pub fn accepts_release(&self, from: Position) -> bool {
        !self.stopped && self.out.is_none() && self.shown == Shown::At(from)
    }

    /// A display refresh outside a requested move. A pending request still owns its answer. A dock
    /// that left its place with no `Hide` asked is wanted there again, once: the system dropped
    /// it, and nobody chose to.
    pub fn refreshed(
        &mut self,
        shown: Shown,
        binding: &mut Binding,
        now: Instant,
    ) -> Option<Request> {
        if self.stopped || self.out.is_some() {
            return None;
        }
        if let (Shown::At(position), Shown::Uncertain) = (self.shown, shown) {
            self.want.get_or_insert(Op::Place(position));
        }
        if let Shown::At(_) = shown {
            self.failed = false;
        }
        self.shown = shown;
        self.send(binding, now)
    }

    /// A move to `position` failed or went unanswered: told only for the newest pick, once no
    /// further try of it waits.
    fn missed(&mut self, position: Position) {
        if self.want != Some(Op::Place(position))
            && self.picked.take_if(|picked| *picked == position).is_some()
        {
            self.failed = true;
        }
    }

    /// The newest want, unless a request is out or the dock is already there; one the binding
    /// can't ask yet waits for the bind's answer.
    fn send(&mut self, binding: &mut Binding, now: Instant) -> Option<Request> {
        self.send_by(binding, now.checked_add(self.answer))
    }

    fn send_by(&mut self, binding: &mut Binding, deadline: Option<Instant>) -> Option<Request> {
        if self.stopped || self.held || self.out.is_some() {
            return None;
        }
        if self.want.is_none()
            && let Some(Deferred::Ready(op)) = self.deferred
        {
            self.deferred = None;
            self.want = Some(op);
        }
        let op = self.want?;
        let there = match (op, self.shown) {
            (Op::Place(wanted), Shown::At(shown)) => wanted == shown,
            (Op::Hide, Shown::Hidden) => true,
            _ => false,
        };
        if there {
            if let Op::Place(position) = op {
                self.picked.take_if(|picked| *picked == position);
            }
            self.want = None;
            return None;
        }
        let due = match op {
            Op::Hide => None,
            _ => Some(deadline?),
        };
        let request = binding.ask(op)?;
        self.out = Some((request, due));
        self.want = None;
        Some(request)
    }
}

#[cfg(test)]
#[path = "dock_tests.rs"]
mod tests;
