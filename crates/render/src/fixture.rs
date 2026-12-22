//! A fake stage for other crates' tests: a real [`Painter`] whose stage thread is a [`Stage`]
//! answering on the test's own thread, so a host shell's pump can be driven without a device.

use std::time::{Duration, Instant};

use kumochi_protocol::geometry::WindowRef;
use kumochi_protocol::message::LeaseGeneration;

use crate::{
    BuildInput, Color, Cursor, Event, Failure, GeometryId, HostId, Opened, Outcome, Painter,
    Renderer, Report, RequestId, Shape, Tick,
    limits::PICTURES,
    stage::{Control, Inbox},
};

/// The kind of request the painter sent, with the ids its answer must quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Open the one host.
    Open {
        /// The host to open.
        host: HostId,
        /// The request its answer quotes.
        request: RequestId,
        /// The window it opens behind.
        behind: Option<WindowRef>,
        /// The lease it is kept out of capture under before it shows.
        lease: Option<LeaseGeneration>,
    },
    /// Place the host behind another window.
    Restack {
        /// The host to place.
        host: HostId,
        /// The request its answer quotes.
        request: RequestId,
        /// The window it goes behind.
        behind: Option<WindowRef>,
    },
    /// Retire the host.
    Retire {
        /// The host to retire.
        host: HostId,
        /// The request its answer quotes.
        request: RequestId,
    },
    /// Drop queued frames and present the cut.
    Barrier {
        /// The request its answer quotes.
        request: RequestId,
    },
    /// One tick at the next refresh.
    Tick,
    /// Keep the host out of capture under a lease.
    Exclude {
        /// The host to cover.
        host: HostId,
        /// The request its answer quotes.
        request: RequestId,
        /// The lease the cover is under.
        lease: LeaseGeneration,
    },
    /// Put back what the host's cover under a lease replaced.
    Restore {
        /// The host to uncover.
        host: HostId,
        /// The request its answer quotes.
        request: RequestId,
        /// The lease the cover was under.
        lease: LeaseGeneration,
    },
}

/// The stage's end of one painter's queues.
#[derive(Debug)]
pub struct Stage {
    inbox: Inbox,
}

/// A hold's pointer line as its host builds it, in a geometry of its own: the white edge at
/// `width`, then the pink core at three fifths of it, both round over the same points.
///
/// # Errors
/// [`Failure::Build`] when the batch can't hold it.
pub fn round_line(
    input: &mut BuildInput,
    points: &[[f32; 2]],
    width: f32,
) -> Result<GeometryId, Failure> {
    let id = GeometryId(u64::MAX);
    input.begin(id, Cursor::START, None)?;
    input.object()?;
    let points = input.push_points(points.iter().copied())?;
    for (rgb, width) in [(0x00FF_FFFF, width), (0x00FF_1493, width * 0.6)] {
        input.shape(Shape::Line {
            points,
            closed: false,
            color: Color { rgb, opacity: 1.0 },
            width,
            dashed: false,
            round: true,
            halo: false,
        })?;
    }
    input.end(None)?;
    Ok(id)
}

/// A painter and the fake stage that reads its queues.
#[must_use]
pub fn painter() -> (Painter, Stage) {
    let (renderer, inbox) = Renderer::linked(|| {});
    (Painter::with(renderer), Stage { inbox })
}

/// A painter whose stage is gone: its first send closes it.
#[must_use]
pub fn closed() -> Painter {
    let (renderer, inbox) = Renderer::linked(|| {});
    drop(inbox);
    Painter::with(renderer)
}

impl Stage {
    /// Whether the painter wants the stage warm.
    #[must_use]
    pub fn warm(&self) -> bool {
        self.inbox.warm()
    }

    /// Every request queued, oldest first.
    #[must_use]
    pub fn controls(&self) -> Vec<Asked> {
        let asked = std::iter::from_fn(|| self.inbox.control().ok()).map(|control| match control {
            Control::Open {
                host,
                request,
                open,
            } => Asked::Open {
                host,
                request,
                behind: open.behind,
                lease: open.lease,
            },
            Control::Restack { host, request, to } => Asked::Restack {
                host,
                request,
                behind: to.behind,
            },
            Control::Retire { request, host } => Asked::Retire { host, request },
            Control::Barrier { request, .. } => Asked::Barrier { request },
            Control::Tick => Asked::Tick,
            Control::Exclude {
                request,
                host,
                lease,
            } => Asked::Exclude {
                host,
                request,
                lease,
            },
            Control::Restore {
                request,
                host,
                lease,
            } => Asked::Restore {
                host,
                request,
                lease,
            },
        });
        asked.collect()
    }

    /// `host` opened on an 8 by 8 display at scale 1.
    pub fn opened(&self, host: HostId, request: RequestId) -> Event {
        self.opened_at(host, request, 1.0)
    }

    /// `host` opened on an 8 by 8 display at `scale`.
    pub fn opened_at(&self, host: HostId, request: RequestId, scale: f32) -> Event {
        self.opened_on(
            host,
            request,
            Opened {
                scale,
                size: [8, 8],
                origin: [0, 0],
                excluded: None,
            },
        )
    }

    /// `host` opened on the display selected by the fixture.
    pub fn opened_on(&self, host: HostId, request: RequestId, display: Opened) -> Event {
        let report = Report::Opened {
            request,
            host,
            result: Ok(display),
        };
        Event::report(&self.inbox, report)
    }

    /// The answer to the oldest queued frame, every listed picture earning `outcome` and every
    /// part of a batch that rode built, with `tick` riding along; none with no frame queued.
    ///
    /// # Panics
    /// Never: a batch holds at most [`PICTURES`] parts.
    #[must_use]
    pub fn answer(&self, outcome: Outcome, tick: Option<Tick>) -> Option<Event> {
        let frame = self.inbox.frame().ok()?;
        let mut outcomes = [None; PICTURES];
        for (place, _) in outcomes.iter_mut().zip(frame.buf.pictures()) {
            *place = Some(outcome);
        }
        let taken = frame
            .input
            .as_ref()
            .map(|batch| u32::try_from(batch.parts().count()).expect("a batch's parts fit"));
        let report = Report::Frame {
            host: frame.host,
            submission: frame.id,
            at: Instant::now(),
            outcomes,
            taken,
            tick,
        };
        Some(Event::frame(&self.inbox, report, frame.buf, frame.input))
    }

    /// The answer to the oldest frame, with the clock its hold actually drew.
    ///
    /// # Panics
    /// If that frame carries no hold or did not use the requested frozen clock.
    #[must_use]
    pub fn hold_answer(&self, elapsed_ms: u32, frozen_at: Option<Instant>) -> Option<Event> {
        self.hold_paint_answer(crate::stage::HoldPaint::Timed(elapsed_ms), frozen_at)
    }

    /// Answers a frozen frame that drew the budget fallback's opaque stroke.
    ///
    /// # Panics
    /// If that frame does not carry the requested frozen hold.
    #[must_use]
    pub fn opaque_hold_answer(&self, frozen_at: Instant) -> Option<Event> {
        self.hold_paint_answer(crate::stage::HoldPaint::Opaque, Some(frozen_at))
    }

    fn hold_paint_answer(
        &self,
        paint: crate::stage::HoldPaint,
        frozen_at: Option<Instant>,
    ) -> Option<Event> {
        self.answer(Outcome::Presented, None).map(|event| {
            assert_eq!(
                event.hold_frame().map(|(line, _)| line.frozen_at),
                Some(frozen_at),
                "the frame must carry the expected hold clock"
            );
            event.with_hold(Some(Ok(paint)))
        })
    }

    /// The oldest frame presented without the requested hold mask.
    ///
    /// # Panics
    /// If that frame does not carry a hold.
    #[must_use]
    pub fn hold_refused(&self) -> Option<Event> {
        self.answer(Outcome::Presented, None).map(|event| {
            assert!(
                event.hold_frame().is_some(),
                "a mask refusal must answer a frame carrying a hold"
            );
            event.with_hold(Some(Err(())))
        })
    }

    /// The barrier `request` was taken and its cut presented.
    pub fn cleared(&self, request: RequestId) -> Event {
        let report = Report::Barrier {
            request,
            cleared: true,
        };
        Event::report(&self.inbox, report)
    }

    /// Any other report, as the stage would post it.
    pub fn report(&self, report: Report) -> Event {
        Event::report(&self.inbox, report)
    }

    /// A tick due now.
    pub fn tick(&self, interval: Option<Duration>) -> Event {
        self.tick_at(Instant::now(), interval)
    }

    /// A tick due on the fixture's clock.
    pub fn tick_at(&self, at: Instant, interval: Option<Duration>) -> Event {
        let tick = Tick { at, interval };
        Event::report(&self.inbox, Report::Tick(tick))
    }
}
