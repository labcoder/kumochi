//! The owner's end of one renderer: it lists the presenter's frames for the stage thread, copies
//! the geometry the host lacks into the batch, keeps the host, the barrier and the deadlines, and
//! hands each answer back to the presenter only while it still stands
//! (docs/development/render.md).

use std::{num::NonZeroU8, time::Instant};

use kumochi_protocol::{
    geometry::{
        PhysicalPoint, VisiblePath, VisiblePoint, VisibleTrail, WindowRef, trail_alpha, trail_first,
    },
    message::{GestureId, LeaseGeneration, SceneId},
};
use kumochi_scene::Frame;
use kumochi_shell_core::presenter::{Drawn, Frames, PaintTicket, Replacement, SceneCache};

use crate::{
    Answer, BatchLease, Cursor, Event, EventSink, Failure, FrameLease, GeometryId, HoldLine,
    HostId, Line, Open, Outcome, Refusal, Refused, RenderCache, Renderer, Report, RequestId,
    Shutdown, SubmissionId, Swap,
    limits::{
        BARRIER_DEADLINE, FRAME_BUFFERS, OPEN_DEADLINE, PICTURES, PRESENT_DEADLINE,
        RETIRE_DEADLINE, ROUND_POINTS,
    },
    record,
    stage::{HoldPaint, LineBuf, Visibility},
};

/// Lists `ticket`'s picture in `buf`, with the backing its scene paints under it.
fn list(
    buf: &mut FrameLease,
    frames: &Frames,
    ticket: PaintTicket,
    frame: &Frame,
    cache: &mut dyn SceneCache,
) -> Result<bool, Failure> {
    let backing = frames.backing(ticket.scene);
    let card = frames.card(ticket.scene);
    record(
        buf,
        ticket.scene,
        ticket.hold_until,
        backing,
        card,
        frame,
        cache,
    )
}

/// What the host holds of one geometry, as far as the owner knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Built whole: a part of it sent again would be skipped.
    Whole,
    /// Built up to this cursor, and the mesh holds it unfinished.
    Until(Cursor),
}

/// A geometry the host holds, or a part of one a batch carries and what it holds once built.
#[derive(Debug, Clone, Copy)]
struct Mark {
    scene: SceneId,
    geometry: GeometryId,
    held: Held,
}

/// What the owner keeps of a submission until its answer comes, and reads the answer by.
#[derive(Debug, Clone, Copy)]
struct Flight {
    id: SubmissionId,
    connection: u64,
    host: HostId,
    seq: u64,
    at: Instant,
    placed: u64,
    pose: u64,
    whole: bool,
    tickets: [Option<(PaintTicket, GeometryId)>; PICTURES],
    parts: [Option<Mark>; PICTURES],
}

/// What one [`Painter::paint`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pass {
    /// A frame went to the stage thread.
    pub submitted: bool,
    /// A picture couldn't be recorded: call `Presenter::paint_failed` once the borrow ends.
    pub failed: bool,
}

/// What [`Painter::take`] leaves for the owner.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Taken {
    /// What the stage thread reported; none for an event of another renderer.
    pub report: Option<Report>,
    /// A picture was marked failed: call `Presenter::paint_failed` once the borrow ends.
    pub failed: bool,
    /// A picture's paint counted: run `take_shown` and `begin_painted`.
    pub counted: bool,
    /// Pose of a complete, current presentation with no handoff keeping an older picture.
    pub presented_pose: Option<u64>,
    /// The waiting restack this event let go, now sent.
    pub restacked: Option<RequestId>,
}

/// The owner's end of one renderer. It submits nothing before a confirmed show, while a barrier
/// is out, while the stage reads the host hidden or on an uncertain host, and passes an answer on
/// only for the current connection and host, at or after the fence.
#[derive(Debug)]
pub struct Painter {
    renderer: Renderer,
    connection: u64,
    host: Option<HostId>,
    shown: bool,
    /// Hidden while the stage reads the host occluded: nothing is owed or submitted until it
    /// reads visible. Apart from `shown`, which the presence owner confirms and revokes.
    visibility: Visibility,
    uncertain: bool,
    opening: Option<(HostId, Instant)>,
    retiring: Option<(HostId, Instant)>,
    barrier: Option<(RequestId, Instant, Option<HostId>)>,
    seq: u64,
    fence: u64,
    last_whole: Option<(u64, u64)>,
    owed: bool,
    flights: [Option<Flight>; FRAME_BUFFERS],
    marks: [Option<Mark>; PICTURES],
    listed: [Option<SceneId>; PICTURES],
    /// The hold's line, which every frame submitted carries.
    line: LineBuf,
    shown_hold: LineBuf,
    hold_receipt: HoldReceipt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldReceipt {
    Awaiting,
    Drawn(HoldPaint),
    Refused,
}

impl Painter {
    /// A painter whose stage thread posts every event to `sink`, which only this painter reads,
    /// and shapes labels in `family`, the measure's.
    #[must_use]
    pub fn new(sink: Box<dyn EventSink>, family: &str) -> Self {
        Self::with(Renderer::new(sink, family))
    }

    #[cfg(test)]
    pub(crate) fn renderer(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    pub(crate) fn with(renderer: Renderer) -> Self {
        Self {
            renderer,
            connection: 0,
            host: None,
            shown: false,
            visibility: Visibility::Visible,
            uncertain: false,
            opening: None,
            retiring: None,
            barrier: None,
            seq: 0,
            fence: 0,
            last_whole: None,
            owed: false,
            flights: [None; FRAME_BUFFERS],
            marks: [None; PICTURES],
            listed: [None; PICTURES],
            line: LineBuf::with_capacity(ROUND_POINTS),
            shown_hold: LineBuf::with_capacity(ROUND_POINTS),
            hold_receipt: HoldReceipt::Awaiting,
        }
    }

    /// Opens the one host topmost; its show is confirmed apart, by [`Painter::shown`].
    pub fn open(&mut self, now: Instant) -> Option<(HostId, RequestId)> {
        self.open_with(now, Open::default())
    }

    /// Opens the one host where `open` asks; its show is confirmed apart, by [`Painter::shown`].
    pub fn open_with(&mut self, now: Instant, open: Open) -> Option<(HostId, RequestId)> {
        let (host, request) = self.renderer.open_with(open)?;
        self.lose();
        self.host = Some(host);
        self.uncertain = false;
        self.opening = Some((host, now + OPEN_DEADLINE));
        Some((host, request))
    }

    /// Places the open host directly behind `behind`, as [`Renderer::restack`] does.
    pub fn restack(&mut self, host: HostId, behind: WindowRef) -> Option<RequestId> {
        self.renderer.restack(host, behind)
    }

    /// Keeps `host` out of capture under `lease`, as [`Renderer::exclude`] does.
    pub fn exclude(&mut self, host: HostId, lease: LeaseGeneration) -> Option<RequestId> {
        self.renderer.exclude(host, lease)
    }

    /// Puts back what `host`'s cover under `lease` replaced, as [`Renderer::restore`] does.
    pub fn restore(&mut self, host: HostId, lease: LeaseGeneration) -> Option<RequestId> {
        self.renderer.restore(host, lease)
    }

    /// The host not yet proved gone, as [`Renderer::unproved`] answers.
    pub fn unproved(&self) -> Option<HostId> {
        self.renderer.unproved()
    }

    /// Retires `host`; no frame is submitted for it from here on.
    pub fn retire(&mut self, host: HostId, now: Instant) -> Option<RequestId> {
        let request = self.renderer.retire(host)?;
        self.retiring = Some((host, now + RETIRE_DEADLINE));
        if self.host == Some(host) {
            self.lose();
        }
        Some(request)
    }

    /// `host`'s show is confirmed: a frame is owed. Nothing is submitted before it, and an
    /// uncertain host is never shown again.
    pub fn shown(&mut self, host: HostId) {
        if self.host == Some(host) && !self.uncertain {
            self.shown = true;
            self.owed = true;
        }
    }

    /// `host`'s show is revoked: nothing more is submitted for it or counted from it, nothing is
    /// owed, and the fence moves, so no answer to a frame from before counts after a later show.
    pub fn hidden(&mut self, host: HostId) {
        if self.host == Some(host) {
            self.invalidate_hold_receipt();
            self.shown = false;
            self.owed = false;
            self.fence = self.seq;
            self.last_whole = None;
        }
    }

    /// A new connection: every answer to a submission of the old one is dropped.
    pub fn reconnect(&mut self) {
        self.invalidate_hold_receipt();
        self.connection += 1;
        self.owed = false;
        self.last_whole = None;
    }

    /// The exact submission still displayed for `pose`, if no later paint can supersede it.
    #[must_use]
    pub fn presented_submission(&self, pose: u64) -> Option<u64> {
        let (seq, presented) = self.last_whole?;
        (presented == pose
            && seq + 1 == self.seq
            && self.shown
            && self.visibility == Visibility::Visible
            && !self.uncertain
            && !self.closed()
            && !self.owed
            && self.barrier.is_none()
            && self.flights.iter().all(Option::is_none))
        .then_some(seq)
    }

    /// Whether a frame is owed: call [`Painter::paint`] at the next turn. Never while nothing can
    /// be submitted: no host shown, a hidden or an uncertain one, or a closed painter.
    #[must_use]
    pub fn owed(&self) -> bool {
        self.owed && self.visibility == Visibility::Visible && !self.uncertain && !self.closed()
    }

    /// Sets the hold's line drawn over every picture, or none. A line past [`ROUND_POINTS`] or
    /// `ROUND_WIDTH`, or with a point not finite, is no line. A change owes a frame.
    pub fn set_line(&mut self, line: Option<Line<'_>>) {
        self.hold_receipt = HoldReceipt::Awaiting;
        self.shown_hold.set(None);
        self.owed |= self.line.set(line);
    }

    /// Sets the live timed line. An unchanging trail still owes a frame for its clock.
    pub fn set_hold(&mut self, hold: HoldLine<'_>) {
        if !self.same_hold(hold) {
            self.hold_receipt = HoldReceipt::Awaiting;
        }
        let changed = self.line.set_hold(hold);
        self.owed |= changed
            || match self.hold_receipt {
                HoldReceipt::Awaiting => true,
                HoldReceipt::Drawn(HoldPaint::Timed(at)) => {
                    hold.samples.len() - trail_first(hold.samples, at) >= 2
                }
                HoldReceipt::Drawn(HoldPaint::Opaque) | HoldReceipt::Refused => false,
            };
    }

    /// Freezes this hold in a new frame, never reusing a moving frame's receipt.
    pub fn freeze_hold(&mut self, gesture: GestureId, at: Instant) -> bool {
        if self.hold_receipt == HoldReceipt::Refused || !self.line.freeze(gesture, at) {
            return false;
        }
        self.forget_hold_receipt();
        self.owed = true;
        true
    }

    /// A refused drawing remains ineligible for capture for its whole hold.
    #[must_use]
    pub fn hold_refused(&self) -> bool {
        self.hold_receipt == HoldReceipt::Refused
    }

    /// A submission could still answer for the current timed trail.
    #[must_use]
    pub fn hold_in_flight(&self) -> bool {
        self.flights.iter().any(Option::is_some)
    }

    fn same_hold(&self, hold: HoldLine<'_>) -> bool {
        self.line
            .hold()
            .is_some_and(|current| hold.gesture == current.gesture && hold.start == current.start)
    }

    fn forget_hold_receipt(&mut self) {
        if matches!(self.hold_receipt, HoldReceipt::Drawn(_)) {
            self.hold_receipt = HoldReceipt::Awaiting;
        }
    }

    fn invalidate_hold_receipt(&mut self) {
        if self
            .line
            .hold()
            .is_some_and(|hold| hold.frozen_at.is_some())
        {
            self.hold_receipt = HoldReceipt::Refused;
        } else {
            self.forget_hold_receipt();
        }
    }

    /// The most recent timed trail requested by the owner.
    #[must_use]
    pub fn hold_line(&self) -> Option<HoldLine<'_>> {
        self.line.hold()
    }

    fn proved_hold(&self, gesture: GestureId) -> Option<(HoldLine<'_>, HoldPaint)> {
        if !self.shown || self.uncertain || self.visibility != Visibility::Visible {
            return None;
        }
        let hold = self.shown_hold.hold().filter(|hold| {
            hold.gesture == gesture
                && self.same_hold(*hold)
                && self
                    .line
                    .hold()
                    .is_some_and(|current| current.frozen_at == hold.frozen_at)
        })?;
        let HoldReceipt::Drawn(at) = self.hold_receipt else {
            return None;
        };
        if hold.frozen_at.is_none() && self.hold_in_flight() {
            return None;
        }
        Some((hold, at))
    }

    /// A matching moving hold received a mask decision and no submission is still out.
    #[must_use]
    pub fn moving_hold_admitted(&self, gesture: GestureId) -> bool {
        self.proved_hold(gesture)
            .is_some_and(|(hold, _)| hold.frozen_at.is_none())
    }

    /// Whether the matching frozen frame still stands, without projecting its points again.
    #[must_use]
    pub fn frozen_hold_valid(&self, gesture: GestureId) -> bool {
        self.proved_hold(gesture)
            .is_some_and(|(hold, _)| hold.frozen_at.is_some())
    }

    /// Whether the matching frozen frame used the opaque stroke rather than the fading mask.
    #[must_use]
    pub fn frozen_hold_is_opaque(&self, gesture: GestureId) -> bool {
        self.proved_hold(gesture)
            .is_some_and(|(hold, paint)| hold.frozen_at.is_some() && paint == HoldPaint::Opaque)
    }

    /// The matching acknowledged trail, never a superseded moving frame.
    #[must_use]
    pub fn visible_hold(&self, gesture: GestureId) -> Option<VisibleTrail> {
        let (hold, paint) = self.proved_hold(gesture)?;
        let first = match paint {
            HoldPaint::Timed(at) => trail_first(hold.samples, at),
            HoldPaint::Opaque => 0,
        };
        let samples = &hold.samples[first..];
        let points = if samples.len() < 2 {
            Vec::new()
        } else {
            samples
                .iter()
                .enumerate()
                .map(|(index, sample)| {
                    let alpha = match paint {
                        HoldPaint::Timed(at) if index + 1 < samples.len() => {
                            NonZeroU8::new(trail_alpha(at.saturating_sub(sample.born_ms)))?
                        }
                        HoldPaint::Timed(_) | HoldPaint::Opaque => NonZeroU8::MAX,
                    };
                    let [x, y] = [0, 1].map(|axis| {
                        hold.display.0.origin[axis].checked_add(i32::from(sample.offset[axis]))
                    });
                    Some(VisiblePoint {
                        point: PhysicalPoint([x?, y?]),
                        alpha,
                    })
                })
                .collect::<Option<Vec<_>>>()?
        };
        Some(VisibleTrail {
            display: hold.display,
            path: VisiblePath::try_from(points).ok()?,
        })
    }

    /// The hold's line as last set; none without one.
    #[must_use]
    pub fn line(&self) -> Option<Line<'_>> {
        self.line
            .get()
            .map(|(points, width)| Line { points, width })
    }

    /// Asks for one tick at the next refresh.
    pub fn want_tick(&mut self) {
        self.renderer.want_tick();
    }

    /// Holds the stage ready for an open, as [`Renderer::warm`] does.
    pub fn warm(&mut self) {
        self.renderer.warm();
    }

    /// Prepares a recognized screen hold's mask on the stage, without showing ink.
    pub fn warm_hold(&mut self, image: [u32; 2]) {
        self.renderer.warm_hold(image);
    }

    /// Whether nothing more can be drawn: the queues are closed, as a lost lease also closes them.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.renderer.closed()
    }

    /// Asks the stage thread to end, for a caller off the UI thread to wait on.
    #[must_use]
    pub fn shutdown(self) -> Shutdown {
        self.renderer.shutdown()
    }

    /// The cut, after the presenter has made it: the fence moves at once, and a barrier keeps
    /// what the frames show now and what the waiting swap names.
    pub fn cut(&mut self, frames: &Frames, now: Instant) {
        self.invalidate_hold_receipt();
        let keep = frames.on_screen();
        self.fence = self.seq;
        self.last_whole = None;
        self.marks = self.marks.map(|mark| {
            mark.filter(|mark| mark.held == Held::Whole && keep.contains(&Some(mark.scene)))
        });
        self.listed = keep;
        if let Some(request) = self.renderer.barrier(keep, frames.swap().map(swap_of)) {
            self.barrier = Some((request, now + BARRIER_DEADLINE, self.host));
        }
    }

    /// Records the frames, copies what the host lacks into the batch and submits them, with the
    /// waiting swap. The successor's geometry goes first, else an unfinished one's continuation.
    /// With no buffer free it owes a frame, and cuts if a picture left with no swap to carry it.
    pub fn paint(&mut self, frames: &Frames, now: Instant) -> Pass {
        self.paint_pose(frames, now, frames.placements())
    }

    /// Records a frame with the caller's pose stamp, echoed only on complete presentation.
    pub fn paint_pose(&mut self, frames: &Frames, now: Instant, pose: u64) -> Pass {
        let Some(host) = self.host.filter(|_| {
            self.shown
                && self.visibility == Visibility::Visible
                && !self.uncertain
                && !self.closed()
        }) else {
            return Pass::default();
        };
        if self.barrier.is_some() {
            self.owed = true;
            return Pass::default();
        }
        let Some(mut buf) = self.renderer.buffer() else {
            let lost = self.flights.iter().all(Option::is_none);
            if lost {
                self.renderer.close();
            }
            debug_assert!(!lost, "every frame buffer is home or in flight");
            self.owed = true;
            if self.left(frames) {
                self.cut(frames, now);
            }
            return Pass::default();
        };
        let swap = frames.swap();
        buf.set_swap(swap.map(swap_of));
        self.hand_over(&mut buf);
        let mut batch = self.renderer.input();
        let (mut tickets, mut parts) = ([None; PICTURES], [None; PICTURES]);
        let mut failed = false;
        let first = swap.map(|swap| swap.successor).or_else(|| self.partial());
        if let (Some(batch), Some(first)) = (batch.as_mut(), first) {
            failed |= frames.paint_with(|ticket, frame, cache| {
                if ticket.scene == first {
                    self.copy(batch, ticket.scene, frame, cache, &mut parts)?;
                }
                Ok::<_, Failure>(Drawn::Later)
            });
        }
        failed |= frames.paint_with(|ticket, frame, cache| {
            if let Some(batch) = batch.as_mut() {
                self.copy(batch, ticket.scene, frame, cache, &mut parts)?;
            }
            if !list(&mut buf, frames, ticket, frame, cache)? {
                return Ok(Drawn::Now);
            }
            let place = tickets.iter_mut().find(|place| place.is_none());
            if let (Some(place), Some(picture)) = (place, buf.pictures().last()) {
                *place = Some((ticket, picture.geometry));
            }
            Ok::<_, Failure>(Drawn::Later)
        });
        if let Some(unused) = batch.take_if(|_| parts[0].is_none()) {
            self.home(None, Some(unused));
        }
        match self.renderer.submit(host, buf, batch) {
            Ok(id) => {
                let free = self.flights.iter_mut().find(|slot| slot.is_none());
                if free.is_none() {
                    self.renderer.close();
                }
                debug_assert!(free.is_some(), "a frame buffer at home means a free flight");
                if let Some(free) = free {
                    *free = Some(Flight {
                        id,
                        connection: self.connection,
                        host,
                        seq: self.seq,
                        at: now,
                        placed: frames.placements(),
                        pose,
                        whole: !failed && swap.is_none(),
                        tickets,
                        parts,
                    });
                }
                self.seq += 1;
                self.owed = false;
                self.listed = tickets.map(|ticket| ticket.map(|(ticket, _)| ticket.scene));
                let listed = |geometry| tickets.iter().flatten().any(|(_, g)| *g == geometry);
                self.marks = self
                    .marks
                    .map(|mark| mark.filter(|mark| listed(mark.geometry)));
                Pass {
                    submitted: true,
                    failed,
                }
            }
            Err(Refused { why, buf, input }) => {
                self.owed = why != Refusal::Closed;
                self.home(Some(buf), input);
                Pass {
                    submitted: false,
                    failed,
                }
            }
        }
    }

    /// Hands the frame buffer the line it lacks.
    fn hand_over(&self, buf: &mut FrameLease) {
        if buf.line().revision() != self.line.revision()
            || buf.line().hold().and_then(|hold| hold.frozen_at)
                != self.line.hold().and_then(|hold| hold.frozen_at)
        {
            buf.set_line(&self.line);
        }
    }

    /// Settles the event, so its buffers are home, then applies what it says if it still stands.
    /// It never submits: the owner calls [`Painter::paint`] when a frame is owed.
    pub fn take(&mut self, event: Event, frames: &Frames, now: Instant) -> Taken {
        self.take_hold(&event);
        let Some(Answer {
            report,
            sent,
            restacked,
            seen,
        }) = self.renderer.settle(event)
        else {
            return Taken::default();
        };
        let mut taken = Taken {
            report: Some(report),
            restacked,
            ..Taken::default()
        };
        match report {
            Report::Frame {
                submission,
                at,
                outcomes,
                taken: built,
                ..
            } => self.answer(frames, (submission, at), outcomes, built, &mut taken),
            Report::Barrier { request, cleared } => {
                if let Some((_, _, stamped)) = self.barrier.filter(|&(out, ..)| out == request) {
                    self.barrier = sent.map(|next| (next, now + BARRIER_DEADLINE, self.host));
                    self.uncertain |= !cleared && stamped.is_some() && stamped == self.host;
                    self.owed |= self.shown && !self.uncertain;
                }
            }
            Report::Opened { host, result, .. } => {
                if self.opening.is_some_and(|(opening, _)| opening == host) {
                    self.opening = None;
                    if result.is_err() {
                        self.lose();
                    }
                }
            }
            Report::Retired { host, .. } => {
                if self.retiring.is_some_and(|(retiring, _)| retiring == host) {
                    self.retiring = None;
                }
            }
            Report::Ended { host, .. }
            | Report::Stopped {
                host: Some(host), ..
            } => {
                if self.host == Some(host) {
                    self.lose();
                }
            }
            Report::Visibility { host } => {
                if let Some(seen) = seen.filter(|_| self.host == Some(host)) {
                    if seen != self.visibility {
                        self.last_whole = None;
                        self.invalidate_hold_receipt();
                    }
                    self.owed |= self.shown
                        && self.visibility == Visibility::Hidden
                        && seen == Visibility::Visible;
                    self.visibility = seen;
                }
            }
            Report::Stopped { .. }
            | Report::Restacked { .. }
            | Report::Excluded { .. }
            | Report::Restored { .. }
            | Report::Tick(_)
            | Report::Warmed => {}
        }
        taken
    }

    fn take_hold(&mut self, event: &Event) {
        let Report::Frame { submission, .. } = *event.as_report() else {
            return;
        };
        if !self.renderer.owns_event(event) || self.hold_receipt == HoldReceipt::Refused {
            return;
        }
        let Some(flight) = self
            .flights
            .iter()
            .flatten()
            .find(|flight| flight.id == submission && self.owns_flight(flight))
        else {
            return;
        };
        let Some((hold, answer)) = event.hold_frame().filter(|(hold, _)| self.same_hold(*hold))
        else {
            return;
        };
        let Some(current) = self.line.hold() else {
            return;
        };
        match answer {
            Some(Err(())) => self.hold_receipt = HoldReceipt::Refused,
            _ if !self.counts(flight) || hold.frozen_at != current.frozen_at => {}
            Some(Ok(at)) => {
                self.shown_hold.set_hold(hold);
                self.hold_receipt = HoldReceipt::Drawn(at);
            }
            None if current.frozen_at.is_some() => self.hold_receipt = HoldReceipt::Refused,
            None => self.forget_hold_receipt(),
        }
    }

    fn owns_flight(&self, flight: &Flight) -> bool {
        flight.connection == self.connection && self.host == Some(flight.host)
    }

    fn counts(&self, flight: &Flight) -> bool {
        self.owns_flight(flight) && self.shown && !self.uncertain && flight.seq >= self.fence
    }

    /// The host the owner must retire, refusing what it showed: a receipt of it is past its
    /// deadline, or a barrier sent while it was current left its cut uncleared. Asked again, it
    /// answers again, except for a late retire, which it names once.
    pub fn overdue(&mut self, now: Instant) -> Option<HostId> {
        let late = |due: Instant| now >= due;
        let barrier = self
            .barrier
            .filter(|&(_, due, stamped)| late(due) && stamped.is_some() && stamped == self.host)
            .and(self.host);
        let flight = self
            .flights
            .iter()
            .flatten()
            .find(|flight| Some(flight.host) == self.host && late(flight.at + PRESENT_DEADLINE))
            .map(|flight| flight.host);
        let host = self
            .opening
            .filter(|&(_, due)| late(due))
            .or_else(|| self.retiring.take_if(|&mut (_, due)| late(due)))
            .map(|(host, _)| host)
            .or(barrier)
            .or(flight)
            .or(self.host.filter(|_| self.uncertain))?;
        if self.host == Some(host) {
            self.uncertain = true;
        }
        Some(host)
    }

    /// The earliest deadline [`Painter::overdue`] would act on: an open, a retire, a barrier
    /// sent while the current host stood or one of its frames; none while nothing is out. An owner
    /// at rest arms one timer for it, and stops once [`Painter::closed`]. A due may be past, and
    /// stays until its receipt comes or the host is retired. An uncertain host has no deadline:
    /// ask `overdue` after every `take` that returns a barrier report.
    #[must_use]
    pub fn next_due(&self) -> Option<Instant> {
        let barrier = self
            .barrier
            .filter(|&(.., stamped)| stamped.is_some() && stamped == self.host)
            .map(|(_, due, _)| due);
        let flights = self
            .flights
            .iter()
            .flatten()
            .filter(|flight| Some(flight.host) == self.host)
            .map(|flight| flight.at + PRESENT_DEADLINE);
        [self.opening, self.retiring]
            .into_iter()
            .flatten()
            .map(|(_, due)| due)
            .chain(barrier)
            .chain(flights)
            .min()
    }

    /// Moves the marks by the parts the stage took, then hands the outcomes to the presenter:
    /// failures first, then what was presented. A failure restarts its geometry, a `Dropped`
    /// clears a whole one, and a pose failure from before the latest re-placement is dropped and
    /// owes a frame. What was presented was seen even when a cut or a lost host voids the answer.
    fn answer(
        &mut self,
        frames: &Frames,
        (submission, at): (SubmissionId, Instant),
        outcomes: [Option<Outcome>; PICTURES],
        built: Option<u32>,
        taken: &mut Taken,
    ) {
        let flight = self
            .flights
            .iter_mut()
            .find_map(|slot| slot.take_if(|flight| flight.id == submission))
            .filter(|flight| flight.connection == self.connection);
        for (ticket, outcome) in flight
            .iter()
            .flat_map(|flight| flight.tickets.iter().zip(outcomes))
        {
            if let (Some((ticket, _)), Some(Outcome::Presented)) = (ticket, outcome) {
                frames.seen(*ticket, at);
            }
        }
        let Some(flight) = flight.filter(|flight| self.counts(flight)) else {
            return;
        };
        let built = built.map_or(0, |built| usize::try_from(built).unwrap_or(usize::MAX));
        for (index, part) in flight.parts.into_iter().flatten().enumerate() {
            self.forget(part.geometry);
            if index < built
                && let Some(room) = self.marks.iter_mut().find(|slot| slot.is_none())
            {
                *room = Some(part);
            }
        }
        let stale = flight.placed < frames.placements();
        let answered = || flight.tickets.iter().zip(outcomes);
        for (ticket, outcome) in answered() {
            let (Some((ticket, geometry)), Some(outcome)) = (ticket, outcome) else {
                continue;
            };
            match outcome {
                Outcome::Failed(Failure::Budget) if stale => {
                    self.forget(*geometry);
                    self.owed = true;
                }
                Outcome::Failed(_) => {
                    self.forget(*geometry);
                    taken.failed |= frames.mark_failed(*ticket);
                }
                Outcome::Dropped => {
                    if self.held(*geometry) == Some(Held::Whole) {
                        self.forget(*geometry);
                    }
                    self.owed = true;
                }
                Outcome::Presented => {}
            }
        }
        let mut whole = flight.whole && !stale && flight.tickets[0].is_some();
        for (ticket, outcome) in answered() {
            if let Some((ticket, _)) = ticket {
                let counted = outcome == Some(Outcome::Presented) && frames.presented(*ticket);
                taken.counted |= counted;
                whole &= counted;
            }
        }
        taken.presented_pose = whole.then_some(flight.pose);
        if flight.seq + 1 == self.seq {
            self.last_whole = whole.then_some((flight.seq, flight.pose));
        }
    }

    /// Copies the next part of a picture's geometry into the batch if the host lacks it. Nothing
    /// is added for a geometry the batch holds, after an unfinished part, or by a copy that
    /// stored nothing.
    fn copy(
        &self,
        batch: &mut BatchLease,
        scene: SceneId,
        frame: &Frame,
        cache: &dyn SceneCache,
        parts: &mut [Option<Mark>; PICTURES],
    ) -> Result<(), Failure> {
        let Some(generation) = frame.generation().filter(|_| !frame.items().is_empty()) else {
            return Ok(());
        };
        let render = RenderCache::bound(cache, generation)?;
        let geometry = render.id();
        let from = match self.held(geometry) {
            Some(Held::Whole) => return Ok(()),
            Some(Held::Until(cursor)) => cursor,
            None => Cursor::START,
        };
        if batch.holds(geometry) || parts.iter().flatten().any(|part| part.held != Held::Whole) {
            return Ok(());
        }
        let to = batch.add(render, from)?;
        let place = parts.iter_mut().find(|place| place.is_none());
        if let Some(place) = place.filter(|_| to != Some(from)) {
            let held = to.map_or(Held::Whole, Held::Until);
            *place = Some(Mark {
                scene,
                geometry,
                held,
            });
        }
        Ok(())
    }

    fn held(&self, geometry: GeometryId) -> Option<Held> {
        let mark = self.marks.iter().flatten().find(|m| m.geometry == geometry);
        mark.map(|mark| mark.held)
    }

    /// The scene whose geometry the host holds unfinished.
    fn partial(&self) -> Option<SceneId> {
        let mark = self.marks.iter().flatten().find(|m| m.held != Held::Whole);
        mark.map(|mark| mark.scene)
    }

    fn forget(&mut self, geometry: GeometryId) {
        self.marks = self
            .marks
            .map(|mark| mark.filter(|mark| mark.geometry != geometry));
    }

    /// Whether a picture the stage lists left the frames with no swap to carry it.
    fn left(&self, frames: &Frames) -> bool {
        let (on_screen, swap) = (frames.on_screen(), frames.swap());
        self.listed.iter().flatten().any(|scene| {
            !on_screen.contains(&Some(*scene))
                && !swap.is_some_and(|swap| swap.replaced.contains(&Some(*scene)))
        })
    }

    /// Takes back leases the stage won't get. A lease of this renderer always has its place at
    /// home, so a refusal here means one was lost, and nothing more is drawn.
    fn home(&mut self, buf: Option<FrameLease>, input: Option<BatchLease>) {
        let buf = buf.is_none_or(|buf| self.renderer.restore_buffer(buf).is_ok());
        let input = input.is_none_or(|input| self.renderer.restore_input(input).is_ok());
        if !(buf && input) {
            self.renderer.close();
        }
        debug_assert!(
            buf && input,
            "a lease kept back is this renderer's and has its place"
        );
    }

    /// The host is gone or ended: nothing of it stands.
    fn lose(&mut self) {
        self.last_whole = None;
        self.invalidate_hold_receipt();
        self.host = None;
        self.shown = false;
        self.visibility = Visibility::Visible;
        self.owed = false;
        self.opening = None;
        self.marks = [None; PICTURES];
        self.listed = [None; PICTURES];
    }
}

fn swap_of(replacement: Replacement) -> Swap {
    Swap {
        successor: replacement.successor,
        replaced: replacement.replaced,
        until: replacement.until,
    }
}
