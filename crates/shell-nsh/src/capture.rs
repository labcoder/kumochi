//! The capture exclusion's owner on the engine thread: shell-core's lease, whose window asks the
//! UI thread answers one surface at a time and whose drawing slot the renderer's host answers for.
//! A lease is published for the capture it covered: a screen hold's release, or a typed send that
//! asks for the screen.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{CaptureFor, LeaseGeneration};
use kumochi_render::HostId;
use kumochi_shell_core::presence::drawing_host::machine::Lease;
pub(crate) use kumochi_shell_core::presence::exclusion::machine::{Ask, Op, Stand};
use kumochi_shell_core::presence::exclusion::machine::{Error, Exclusion, Key, Slot};

/// A receipt as the engine holds it: the serial the UI thread keeps the window's affinity under,
/// which isn't `Send` and never leaves that thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) life: u64,
}

/// What a slot's receipt names: a window the UI thread holds, or the renderer's drawing host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Receipt {
    Window(Held),
    Host(HostId),
}

/// Where one ask goes, with the receipt its slot holds as it goes and, for the drawing host, the
/// lease its cover is under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Window(Ask, Option<Held>),
    Drawing(Ask, Option<HostId>, LeaseGeneration),
}

/// What the UI thread, or the drawing host, did with one ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply<R = Held> {
    /// A snapshot's receipt, or `None` for a slot with no surface here.
    Read(Option<R>),
    /// The exclude or restore is applied.
    Done,
    /// The window couldn't be read or changed, or the receipt isn't its slot's any more.
    Failed,
    /// The receipt's window is destroyed.
    Gone,
    /// The UI thread dropped the ask without answering it.
    Lost,
}

impl<R> Reply<R> {
    fn map<S>(self, receipt: impl FnOnce(R) -> S) -> Reply<S> {
        match self {
            Self::Read(read) => Reply::Read(read.map(receipt)),
            Self::Done => Reply::Done,
            Self::Failed => Reply::Failed,
            Self::Gone => Reply::Gone,
            Self::Lost => Reply::Lost,
        }
    }
}

/// One ask, the receipt it carried and the UI thread's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) ask: Ask,
    pub(crate) held: Option<Held>,
    pub(crate) reply: Reply,
}

/// Why a capture's lease didn't begin: fixed and content-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The hold wasn't admitted as a screen hold.
    NoAdmission,
    /// The screen watch or its display evidence is unavailable.
    NoWatch,
    /// The panel is arriving or a retiring window has not confirmed its hide.
    TypingChanging,
    /// The open window's exclusion has not been proved across native restore.
    WindowUnproved,
    /// A native route could no longer prove exclusion: final.
    RouteLost,
    /// No open connection.
    NoSession,
    /// The shell is quitting: final.
    Quitting,
    /// A lease or its restoration debt is still held, or the generations ran out.
    Busy,
}

/// The one lease, and the published one the brain hears of if it lapses.
#[derive(Default)]
pub(crate) struct Capture {
    exclusion: Exclusion<Receipt>,
    /// The lease begun last, whose lifetime the pump's tick ends.
    key: Option<Key>,
    /// The lease a written `ScreenRelease` or pictured typed turn named, until the brain can no
    /// longer use it.
    published: Option<Published>,
    /// The instant the pump was last asked to tick at.
    woken: Option<Instant>,
    /// A native route could no longer prove exclusion: final.
    lost: bool,
}

#[derive(Debug)]
struct Published {
    session: u64,
    input: CaptureFor,
    lapse: Option<LeaseGeneration>,
    until: Option<Instant>,
}

impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture")
            .field("stand", &self.stand())
            .field("published", &self.published)
            .field("lost", &self.lost)
            .finish_non_exhaustive()
    }
}

impl Capture {
    /// Begins `input`'s lease on `session` at `now`, refused after a lost route, with no
    /// connection, or while a lease or its debt is still held.
    pub(crate) fn request(
        &mut self,
        session: Option<u64>,
        input: CaptureFor,
        now: Instant,
    ) -> Result<LeaseGeneration, Refusal> {
        if self.lost {
            return Err(Refusal::RouteLost);
        }
        if self.has_published_capture(now) {
            return Err(Refusal::Busy);
        }
        let session = session.ok_or(Refusal::NoSession)?;
        let key = self
            .exclusion
            .begin(session, input, now)
            .map_err(|_| Refusal::Busy)?;
        self.key = Some(key);
        Ok(key.generation())
    }

    pub(crate) fn live(
        &self,
        session: u64,
        input: CaptureFor,
        generation: LeaseGeneration,
        now: Instant,
    ) -> bool {
        self.exclusion.matches(session, input)
            && self.exclusion.live(generation)
            && self.exclusion.deadline().is_some_and(|until| now < until)
    }

    /// Whether a published capture may still be taking its frame under a lease that has ended,
    /// whatever ended it. Until that capture's matching finish or the lease's deadline, nothing
    /// is put back and what opens is still covered: the one place a published lease waits.
    fn holds_back(&self, now: Instant) -> bool {
        matches!(self.stand(), Stand::Restoring | Stand::Debt)
            && self.exclusion.deadline().is_some_and(|until| now < until)
            && (self.published.as_ref())
                .is_some_and(|capture| self.exclusion.matches(capture.session, capture.input))
    }

    /// The next ask, routed by its slot; none while a published capture holds its restores back.
    pub(crate) fn next(&mut self, now: Instant) -> Option<Route> {
        if self.holds_back(now) {
            return None;
        }
        let ask = self.exclusion.next_ask()?;
        let receipt = self.exclusion.receipt(ask.slot).copied();
        if ask.slot == Slot::Drawing
            && let Some(key) = self.key
        {
            let host = receipt.and_then(|receipt| match receipt {
                Receipt::Host(host) => Some(host),
                Receipt::Window(_) => None,
            });
            return Some(Route::Drawing(ask, host, key.generation()));
        }
        let held = receipt.and_then(|receipt| match receipt {
            Receipt::Window(held) => Some(held),
            Receipt::Host(_) => None,
        });
        Some(Route::Window(ask, held))
    }

    /// The lease the drawing host is opened and counted under. One a published capture holds
    /// back is still in force, so a host that opens meanwhile is covered.
    pub(crate) fn lease(&self, now: Instant) -> Option<Lease> {
        let stand = if self.holds_back(now) {
            Stand::Acquiring
        } else {
            self.stand()
        };
        Lease::of(stand, self.key?.generation())
    }

    /// The drawing host `host` was opened under `lease`, which covered it: while that lease
    /// stands, its slot holds it, to be excluded before the lease is live again and put back
    /// when the lease ends, even one revoked before its first snapshots are all in. Says whether
    /// the lease holds it; one already over can't, and its caller puts the host back.
    pub(crate) fn bound(&mut self, host: HostId, lease: LeaseGeneration) -> bool {
        let receipt = Receipt::Host(host);
        if !self.exclusion.owns(lease) {
            return false;
        }
        // A refusal is the lease's own: a bound slot revoked it, and a revoked one is restoring.
        self.exclusion.opened_covered(Slot::Drawing, receipt).ok();
        self.exclusion.receipt(Slot::Drawing) == Some(&receipt)
    }

    /// `lease` failed, as the drawing host's open under it or a release under it: that lease, and
    /// no later one, is revoked.
    pub(crate) fn revoked(&mut self, lease: LeaseGeneration) {
        if self.exclusion.owns(lease) {
            self.revoke();
        }
    }

    /// The drawing host is proved gone: its slot settles without a restore if it holds `host`.
    pub(crate) fn host_gone(&mut self, host: HostId, now: Instant) {
        self.exclusion.gone(
            Slot::Drawing,
            |receipt| *receipt == Receipt::Host(host),
            now,
        );
    }

    /// The drawing host's `reply` to `ask` at `now`, as `answered` takes a window's.
    pub(crate) fn drawing_answered(&mut self, ask: Ask, reply: Reply<HostId>, now: Instant) {
        self.settle(ask, reply.map(Receipt::Host), None, now);
    }

    /// The UI thread's `answer` at `now`. A failure revokes the lease and a failed restore stays
    /// as debt; a destruction counts only for the receipt its slot holds now. A lost route is
    /// final and revokes any lease, granted or not.
    pub(crate) fn answered(&mut self, answer: Answer, now: Instant) {
        let Answer { ask, held, reply } = answer;
        self.settle(
            ask,
            reply.map(Receipt::Window),
            held.map(Receipt::Window),
            now,
        );
    }

    fn settle(&mut self, ask: Ask, reply: Reply<Receipt>, held: Option<Receipt>, now: Instant) {
        let done = if reply == Reply::Done {
            Ok(())
        } else {
            Err(Error::Surface)
        };
        match (ask.op, reply) {
            (_, Reply::Gone) => {
                self.exclusion
                    .gone(ask.slot, |receipt| Some(*receipt) == held, now);
            }
            (Op::Snapshot, Reply::Read(read)) => self.exclusion.snapshot(ask.id, Ok(read), now),
            (Op::Snapshot, _) => self.exclusion.snapshot(ask.id, Err(Error::Surface), now),
            (Op::Exclude, _) => self.exclusion.excluded(ask.id, done, now),
            (Op::Restore, _) => self.exclusion.restored(ask.id, done),
        }
        if reply == Reply::Lost {
            self.route_lost();
        }
    }

    pub(crate) fn route_lost(&mut self) {
        // Once: a stale ask's loss ends a granted lease too, and a restore asked again can't loop.
        if !std::mem::replace(&mut self.lost, true) {
            self.revoke();
        }
    }

    /// The acquire's bound and the lease's lifetime at `now`: what is still out at the bound has
    /// failed, and a lease at its deadline is revoked, its failed restores asked again. `woke` is
    /// the instant the timer that delivered this tick was armed for, if it was one: only the
    /// lease's own wake delivered before its instant is asked for again. Any other tick, such as
    /// playback's or the clipboard's, leaves the armed instant standing, so one deadline arms one
    /// wake.
    pub(crate) fn tick(&mut self, now: Instant, woke: Option<Instant>) {
        self.exclusion.overdue(now);
        if let Some(key) = self.key {
            self.exclusion.lapse(key, now);
        }
        if let Some(at) = self.woken
            && woke == Some(at)
            && now < at
        {
            self.woken = None;
        }
    }

    /// When the pump must next tick, once for each instant: the acquire's bound while it is out,
    /// else the lease's end.
    pub(crate) fn wake(&mut self) -> Option<Instant> {
        let due = self
            .exclusion
            .bound()
            .or_else(|| self.exclusion.deadline())
            .into_iter()
            .chain(self.published.as_ref().and_then(|capture| capture.until))
            .min();
        (due != std::mem::replace(&mut self.woken, due))
            .then_some(due)
            .flatten()
    }

    /// `input`'s capture on `session` ended: its lease goes back, and that is no lapse.
    pub(crate) fn finished(&mut self, session: u64, input: CaptureFor) {
        self.published
            .take_if(|published| published.session == session && published.input == input);
        if self.exclusion.matches(session, input) {
            self.exclusion.revoke();
        }
    }

    /// Ends the lease. An unpublished one restores at once; a published one's windows stay
    /// covered until its capture's finish or the lease's deadline ([`Self::holds_back`]).
    pub(crate) fn revoke(&mut self) {
        self.exclusion.revoke();
    }

    /// The published lease that stopped protecting capture before its capture ended, once.
    pub(crate) fn lapsed(&mut self, now: Instant) -> Option<(u64, LeaseGeneration)> {
        let capture = self.published.as_mut()?;
        let lapse = capture
            .lapse
            .take_if(|lease| !self.exclusion.live(*lease))
            .map(|lease| (capture.session, lease));
        if capture.until.is_some_and(|until| now >= until) {
            self.published = None;
        }
        lapse
    }

    pub(crate) fn has_published_capture(&self, now: Instant) -> bool {
        self.published
            .as_ref()
            .is_some_and(|capture| capture.until.is_none_or(|until| now < until))
    }

    pub(crate) fn blocks_picker(&self, now: Instant) -> bool {
        matches!(self.stand(), Stand::Acquiring | Stand::Granted) || self.has_published_capture(now)
    }

    /// Notes a written `ScreenRelease` or pictured typed turn. Its stamp precedes lease
    /// acquisition; the brain's latest start plus its capture deadline cannot extend past this
    /// lease's end.
    pub(crate) fn publish(&mut self, lease: LeaseGeneration, session: u64, input: CaptureFor) {
        self.published = Some(Published {
            session,
            input,
            lapse: Some(lease),
            until: self
                .exclusion
                .deadline()
                .filter(|_| self.exclusion.matches(session, input) && self.exclusion.live(lease)),
        });
    }

    pub(crate) fn stand(&self) -> Stand {
        self.exclusion.stand()
    }
}
