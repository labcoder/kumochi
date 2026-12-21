//! The drawing owner for this shell: shell-core's sequences over the link, its session and
//! settings as the reducer holds them, the presenter and the renderer's painter beside them, and
//! what the pump owes them after each event. Every build whose platform wires the Drawing role
//! starts it; a platform without the role refuses every drawing (docs/development/shell-nsh.md).

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};

use async_channel::{RecvError, Sender, TryRecvError};
use atomic_waker::AtomicWaker;
use concurrent_queue::{ConcurrentQueue, PopError, PushError};
use kumochi_protocol::constants::StartMode;
use kumochi_protocol::geometry::{
    DisplayRef, PhysicalPoint, PhysicalRect, TrailSample, VisiblePath, VisibleTrail, WindowRef,
};
use kumochi_protocol::message::{GestureId, Look};
use kumochi_render::limits::{PICTURES, ROUND_POINTS, SINK_EVENTS};
use kumochi_render::{
    Event, EventSink, HoldLine, HostId, Painter, Report, RequestId, Stack, Stager,
};
use kumochi_scene::display::TextMeasure;
#[cfg(test)]
use kumochi_scene::geom::Rect;
use kumochi_scene::layout::{DEFAULT_CANVAS, SurfaceGeometry};
use kumochi_scene::theme::Theme;
use kumochi_shell_core::input::path::PathRecorder;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::link::policy::Sent;
use kumochi_shell_core::presence::drawing_host::machine::{
    DrawingHost, HostError, Lease, Opened, Terms,
};
use kumochi_shell_core::presence::frame_rate::FrameLoop;
use kumochi_shell_core::presence::geometry::Layout;
use kumochi_shell_core::presence::role::{Capability, Report as Roles, Role};
use kumochi_shell_core::presence::stage::machine::{Placed, settle};
use kumochi_shell_core::presenter::owner::{self, Port};
use kumochi_shell_core::presenter::{Completion, Presenter, Sample};
use kumochi_shell_core::voice::line::{EDGE, Sampler, shrink};
#[cfg(test)]
use kumochi_shell_core::{link::LinkHandle, settings::Settings};

use crate::platform::capture::Reply;
use crate::platform::shell::{Act, DockGeometry, NativeEvent, WatchAsk};
use crate::platform::{Os, Watch};

mod cover;
mod driver;
mod marks;
mod paint_stamps;
mod prepare;

pub(crate) use cover::Bound;
use cover::{Covers, HostDriver, answer};
pub(crate) use driver::Driver;

pub(crate) use prepare::text_profiles;

/// A preparation to run off the engine thread with a text measure.
pub(crate) type Work = Box<dyn FnOnce(&mut dyn TextMeasure) -> Completion + Send>;

/// Runs a preparation off the engine thread; its completion comes back to the pump.
pub(crate) type Spawn = Box<dyn FnMut(Work)>;

/// The scene watchdog's deadline and the session it was armed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Watchdog {
    pub(crate) deadline: Instant,
    pub(crate) generation: Option<u64>,
}

/// How long the drawings wait for the dock and the host to agree on a new scale before they're
/// refused.
// shortcut: a margin over a display change's dock pass and host reopen, neither measured; measure
// both before drawings are switched on (OSC-1359).
const SCALE_WAIT: Duration = Duration::from_secs(2);

/// Whether a build draws: its platform wires the drawing stage, and that stage `hosts` live
/// drawings or the launch asks the `replay`, which the shell's drawing admission alone admits
/// (`app::start_mode`) and whose fresh profile holds no stored drawing for a dormant host to
/// refuse. So a build that may not replay still draws where its stage hosts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "render's gate, passed in so each system's row runs on any host"
)]
pub(crate) fn draws(report: Roles, hosts: bool, replay: StartMode) -> bool {
    report.get(Role::Drawing) == Capability::Available && (hosts || replay == StartMode::Draw)
}

/// The stage thread's route to the pump: a lock-free queue as deep as [`SINK_EVENTS`], which the
/// stage never has more unsettled than, and the pump's waker. The queue never waits, locks or
/// allocates, and an event it can't take comes back; closing it ends posts, and the pump hears the
/// end once it has taken what was queued.
// shortcut: waking a waiting pump runs NativeShell's task waker, which takes its own locks; measure
// the stage's post through that wake before drawings are switched on (OSC-1359).
struct Route {
    queue: ConcurrentQueue<Event>,
    waker: AtomicWaker,
}

/// The stage thread's end of the route.
pub(crate) struct Sink(Arc<Route>);

impl EventSink for Sink {
    fn post(&self, event: Event) -> Result<(), Event> {
        self.0.queue.push(event).map_err(PushError::into_inner)?;
        self.0.waker.wake();
        Ok(())
    }
}

/// The stage is gone.
impl Drop for Sink {
    fn drop(&mut self) {
        self.0.queue.close();
        self.0.waker.wake();
    }
}

#[cfg(test)]
impl Sink {
    /// The events posted and not yet taken.
    pub(crate) fn len(&self) -> usize {
        self.0.queue.len()
    }
}

/// The pump's end of the route.
pub(crate) struct Events(Arc<Route>);

impl Events {
    /// The next event, without waiting.
    pub(crate) fn try_recv(&self) -> Result<Event, TryRecvError> {
        self.0.queue.pop().map_err(|error| match error {
            PopError::Empty => TryRecvError::Empty,
            PopError::Closed => TryRecvError::Closed,
        })
    }

    /// The next event, or the route's end once nothing is queued; `cx` is woken by the next post.
    pub(crate) fn poll_recv(&self, cx: &mut Context<'_>) -> Poll<Result<Event, RecvError>> {
        let heard = |tried| match tried {
            Ok(event) => Poll::Ready(Ok(event)),
            Err(TryRecvError::Closed) => Poll::Ready(Err(RecvError)),
            Err(TryRecvError::Empty) => Poll::Pending,
        };
        if let Poll::Ready(event) = heard(self.try_recv()) {
            return Poll::Ready(event);
        }
        self.0.waker.register(cx.waker());
        heard(self.try_recv())
    }

    /// Ends posts; what was queued can still be taken.
    pub(crate) fn close(&self) {
        self.0.queue.close();
    }
}

/// The pump is gone: later posts come back to the stage.
impl Drop for Events {
    fn drop(&mut self) {
        self.close();
    }
}

/// A painter's sink and the pump's end of its route.
pub(crate) fn route() -> (Sink, Events) {
    let route = Arc::new(Route {
        queue: ConcurrentQueue::bounded(SINK_EVENTS),
        waker: AtomicWaker::new(),
    });
    (Sink(Arc::clone(&route)), Events(route))
}

/// The window the drawing host sits directly behind: the dock's, as its last confirmed placement
/// pass read it. Only whether there is one prints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Anchor(pub(crate) WindowRef);

impl fmt::Debug for Anchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Anchor").field("anchored", &true).finish()
    }
}

/// The restack for the current anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restack {
    None,
    /// Sent: its receipt answers for the anchor.
    Sent(RequestId),
    /// Waiting behind the one out; its id comes when the painter sends it.
    Waiting,
}

/// The drawing owner's state beside the shell's link: the presenter, the painter, and what the
/// pump owes them.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts: a sample changed, a refusal owed, a cut owed, the stage warmed"
)]
pub(crate) struct Drawings {
    presenter: Presenter,
    frames: FrameLoop,
    watchdog: Option<Watchdog>,
    painter: Painter,
    spawn: Spawn,
    /// The last sample the owner synced, for the host.
    sample: Option<Sample>,
    /// A sample changed since the painter last had one.
    dirty: bool,
    /// The painter's due `overdue` was asked at and that still stands, so it isn't woken for again.
    asked: Option<Instant>,
    /// The renderer's host, driven by its receipts; paints count only while it counts them.
    host: DrawingHost<HostId>,
    /// The window the host sits behind, from the dock's last confirmed placement pass.
    anchor: Option<WindowRef>,
    /// The restack for the current anchor, whose receipt can retire the host.
    restack: Restack,
    /// A receipt left the host unable to show the drawing: refused at the next settle, in place of
    /// its first sync.
    refuse: bool,
    /// The quit's wait for the host's proof: dropped once no retire is out.
    proved: Option<Sender<()>>,
    /// The quit began: the host is retired for the last time and no drawing is refused again.
    quitting: bool,
    /// A cut is owed to the painter. Owing one twice owes one.
    cut: bool,
    /// The dock's last settled placement, which drawings keep clear of.
    dock: Option<DockGeometry>,
    pose: u64,
    presented_pose: Option<u64>,
    reserved_panel: Option<u64>,
    /// The stage drawings were last given, kept through a panel closing while they show.
    placed: Option<Placed>,
    /// The host and the scale it opened at, from its open's receipt.
    host_scale: Option<(HostId, f32)>,
    /// While the scales disagree, when the drawings are refused if they still do; none while they
    /// agree.
    mismatch: Option<Instant>,
    /// What the root must do: a sealed session's end.
    acts: Vec<Act>,
    /// What each stop sent the brain came to, for the pump's speaker.
    told: Vec<(Session, Sent)>,
    /// The capture lease the host is opened and counted under, as the capture owner last set it.
    lease: Option<Lease>,
    /// The capture asks whose exclude and restore are out, keyed by the renderer's request.
    covers: Covers,
    /// What the host's drawing slot owes the capture owner, oldest first.
    bound: Vec<Bound>,
    /// The stage has reported a warm, or it has stopped: what the draw-timing question waits for.
    warmed: bool,
    /// What picks the palette of drawings begun next.
    look: PaletteLook,
    /// The palette of the look as shown, which a Gate preset's look takes.
    shown: Arc<Theme>,
    /// Whether the system's apps are dark now, which Match system takes.
    system_dark: fn() -> bool,
    /// The draw-timing fixture's stamp of the frame whose paint is being counted.
    presented: Option<paint_stamps::Presented>,
    /// The running screen hold's line, sampled on each of the stage's ticks.
    line: Option<HeldLine>,
    /// The line's points as the painter takes them, reserved once.
    points: Vec<TrailSample>,
    /// Where the pointer is, and the primary display the host covers.
    pub(crate) cursor: fn() -> Option<PhysicalPoint>,
    pub(crate) primary: fn() -> Option<(PhysicalRect, f32)>,
    /// The presenter's screen sources, as asks for the UI thread.
    relay: marks::Relay,
    /// The hold whose release the screen watch was last told of.
    watched: Option<marks::Watched>,
}

struct HeldLine {
    sampler: Sampler,
    start: Instant,
    scale: f32,
    receipted_qpc: Option<u64>,
}

/// What picks the palette of drawings begun next.
#[derive(Clone, Copy)]
enum PaletteLook {
    /// The saved look, as soon as settings bring it.
    Saved(Look),
    /// The look as shown, which a Gate preset holds for the launch.
    Shown,
}

impl Drawings {
    /// `painter` posts to the route the pump reads; `spawn`'s completions come back to it too;
    /// `system_dark` reads the system's scheme, which Match system takes.
    /// The painter's stage stays cold until [`Drawings::wake`].
    pub(crate) fn new(
        mut presenter: Presenter,
        painter: Painter,
        spawn: Spawn,
        system_dark: fn() -> bool,
    ) -> Self {
        let relay = marks::Relay::default();
        presenter.watch_sources(Box::new(relay.clone()));
        let mut drawings = Self {
            presenter,
            frames: FrameLoop::default(),
            watchdog: None,
            painter,
            spawn,
            sample: None,
            dirty: false,
            asked: None,
            host: DrawingHost::default(),
            anchor: None,
            restack: Restack::None,
            refuse: false,
            proved: None,
            quitting: false,
            cut: false,
            dock: None,
            pose: 0,
            presented_pose: None,
            reserved_panel: None,
            placed: None,
            host_scale: None,
            mismatch: None,
            acts: Vec::new(),
            told: Vec::new(),
            lease: None,
            covers: Covers::default(),
            bound: Vec::new(),
            warmed: false,
            look: PaletteLook::Saved(Look::MatchSystem),
            shown: Arc::new(Theme::default()),
            system_dark,
            presented: None,
            line: None,
            points: Vec::with_capacity(ROUND_POINTS),
            cursor: Os::cursor,
            primary: Os::primary_display,
            relay,
            watched: None,
        };
        drawings.retheme();
        drawings
    }

    /// Whether the stage has reported a warm, making the device or leaving it to the first open,
    /// or has stopped.
    pub(crate) fn warmed(&self) -> bool {
        self.warmed
    }

    /// The draw-timing fixture stamps each step's accepted paint on the input counter, the brain's
    /// clock, beside the brain's receipt; a platform without that counter stamps nothing.
    pub(crate) fn stamp_paints(&mut self) {
        let Some(counter) = Os::INPUT_COUNTER else {
            return;
        };
        let Some((out, presented)) = paint_stamps::open() else {
            return;
        };
        paint_stamps::observe(&mut self.presenter, counter, out, Rc::clone(&presented));
        self.presented = Some(presented);
    }

    /// A hold or a run started: the stage makes its device and label raster now, off this thread,
    /// behind the speech or the model's first step, and holds them until render's `WARM_IDLE`
    /// passes with nothing drawn.
    pub(crate) fn wake(&mut self) {
        self.painter.warm();
    }

    /// The drawing owner and its stage route for a build that draws ([`draws`]), its
    /// preparations' completions posted to `natives`.
    ///
    /// # Errors
    /// The renderer or a preparation thread didn't start: the shell must draw and can't, so it
    /// links nothing (`shell::linked`).
    pub(crate) fn started(
        system_dark: fn() -> bool,
        natives: &Sender<NativeEvent>,
    ) -> io::Result<(Self, Events)> {
        let natives = natives.clone();
        // A closed route means the pump has ended, and nothing is left to settle the completion.
        Self::start(system_dark, move |done| {
            drop(natives.try_send(NativeEvent::Prepared(Box::new(done))));
        })
    }

    /// A presenter on the overlay surface staged by the renderer's `Stager`, a painter that shapes
    /// labels in the measure's family and posts to the returned route, and the preparation
    /// threads, whose completions go to `done`. Match system reads the system's scheme with
    /// `system_dark`.
    ///
    /// # Errors
    /// The renderer is closed, or the OS refused a preparation thread.
    pub(crate) fn start(
        system_dark: fn() -> bool,
        done: impl Fn(Completion) + Clone + Send + 'static,
    ) -> io::Result<(Self, Events)> {
        let (sink, events) = route();
        let painter = Painter::new(Box::new(sink), prepare::FAMILY);
        Self::ready(painter, || prepare::workers(done), system_dark)
            .map(|drawings| (drawings, events))
    }

    /// The owner over `painter`, once it is open and `workers` started the preparation threads.
    ///
    /// # Errors
    /// The renderer is closed (its platform refused the stage's wake), or `workers` failed.
    fn ready(
        painter: Painter,
        workers: impl FnOnce() -> io::Result<Spawn>,
        system_dark: fn() -> bool,
    ) -> io::Result<Self> {
        if painter.closed() {
            return Err(io::Error::other("the renderer is closed"));
        }
        let spawn = workers()?;
        let surface = SurfaceGeometry::Overlay {
            default_canvas: DEFAULT_CANVAS,
        };
        let presenter =
            Presenter::new(surface, Arc::new(Theme::default()), Box::new(Stager::new()));
        Ok(Self::new(presenter, painter, spawn, system_dark))
    }

    /// The palette of the look as shown changed; under Match system, the system's scheme may have.
    pub(crate) fn palette(&mut self, shown: Arc<Theme>) {
        self.shown = shown;
        self.retheme();
    }

    /// Settings saved `look`: Day and Dusk pick their palette now, before the window shows them.
    pub(crate) fn saved_look(&mut self, look: Look) {
        if let PaletteLook::Saved(saved) = &mut self.look {
            *saved = look;
            self.retheme();
        }
    }

    /// A Gate preset holds the look as shown for the launch, whatever is saved.
    pub(crate) fn hold_shown_look(&mut self) {
        self.look = PaletteLook::Shown;
        self.retheme();
    }

    /// Drawings begun from now on take the palette; a shown one keeps its own.
    fn retheme(&mut self) {
        let theme = match self.look {
            PaletteLook::Saved(Look::Dusk) => Arc::new(Theme::default()),
            // Read here, not taken from the window, which reports only after it applies the look.
            PaletteLook::Saved(Look::MatchSystem) if (self.system_dark)() => {
                Arc::new(Theme::default())
            }
            PaletteLook::Saved(Look::Day | Look::MatchSystem) => Arc::new(Theme::light()),
            PaletteLook::Shown => Arc::clone(&self.shown),
        };
        self.presenter.set_theme(theme);
    }

    /// What is drawn and moving, for Esc's decision.
    pub(crate) fn presenter(&self) -> &Presenter {
        &self.presenter
    }

    pub(crate) fn panel_site(
        &self,
    ) -> Option<kumochi_shell_core::presence::stage::admission::Site> {
        self.dock.map(DockGeometry::panel_site)
    }

    fn change_pose(&mut self) {
        self.pose += 1;
        self.dirty = true;
    }

    fn overlaps_panel(&self, panel: kumochi_scene::geom::Rect) -> bool {
        let mut cards = [None; kumochi_protocol::message::MAX_VISIBLE_SCENES];
        self.presenter.cards(&mut cards);
        cards
            .into_iter()
            .flatten()
            .any(|card| card.0.intersects(panel))
    }

    pub(crate) fn clear_panel_site(
        &self,
    ) -> Option<kumochi_shell_core::presence::stage::admission::Site> {
        let site = self.panel_site()?;
        let empty = !self.host.counted()
            && self.painter.unproved().is_none()
            && !self.presenter.holds_scenes();
        let presented = self.host.counted()
            && self.presented_pose == Some(self.pose)
            && self.scales_agree()
            && !self.cut
            && !self.refuse;
        (empty || (presented && !self.overlaps_panel(site.bounds()))).then_some(site)
    }

    /// The stage drawings were last given.
    #[cfg(test)]
    pub(crate) fn stage(&self) -> Option<Rect> {
        self.placed.map(|placed| placed.stage())
    }

    /// Whether a frame drawn now lands in the units it was placed in: false while the host whose
    /// paints count shows at another scale than the dock settled at. A host that can't paint
    /// (opening, uncounted, retiring or lost) disagrees with nothing, so it keeps no scale wait.
    fn scales_agree(&self) -> bool {
        let counted = self.host.tracked().filter(|_| self.host.counted());
        let host = self.host_scale.filter(|(host, _)| Some(*host) == counted);
        let dock = self.dock.map(|g| g.scale);
        host.zip(dock)
            .is_none_or(|((_, host), dock)| host.to_bits() == dock.to_bits())
    }

    /// The owed cut, once: true when a cut came since the last take.
    fn take_cut(&mut self) -> bool {
        std::mem::take(&mut self.cut)
    }

    /// What the root must do, in order.
    pub(crate) fn take_acts(&mut self) -> std::vec::Drain<'_, Act> {
        self.acts.drain(..)
    }

    /// What the presenter asked of the screen sources since last taken, for the UI thread.
    pub(crate) fn take_watch_asks(&mut self) -> Vec<WatchAsk> {
        self.relay.take_asks()
    }

    pub(crate) fn watchdog(&self) -> Option<Watchdog> {
        self.watchdog
    }

    /// Closes the route, so a later post comes back to the stage, then settles the events it
    /// still holds without applying them, so their leases are home.
    pub(crate) fn drain(&mut self, events: &Events) {
        events.close();
        let frames = self.presenter.frames();
        while let Ok(event) = events.try_recv() {
            let _settled = self.painter.take(event, &frames.borrow(), Instant::now());
        }
    }

    /// Opens the host for a visible sample, as a settle would, and keeps that sample until the
    /// owner syncs another; the open's receipt shows it.
    #[cfg(test)]
    pub(crate) fn open(&mut self) {
        let sample = Sample {
            visible: true,
            changed: false,
        };
        self.sample = Some(sample);
        let terms = self.terms(Instant::now());
        let frames = self.presenter.frames();
        let opened = self.host.sync(
            &mut HostDriver(&mut self.painter, &mut self.bound),
            &frames,
            sample,
            terms,
        );
        assert_eq!(opened, Ok(()), "the open is sent");
    }

    /// Starts a screen hold's line at `origin` on the primary display, which the host covers;
    /// none when that display can't be read. The stage ticks for it; the hold's start woke it.
    pub(crate) fn start_line(&mut self, gesture: GestureId, origin: PhysicalPoint, at: Instant) {
        self.stop_line();
        let Some((display, scale)) = (self.primary)() else {
            return;
        };
        let recorder = PathRecorder::new(origin, scale, display);
        self.line = Some(HeldLine {
            sampler: Sampler::new(gesture, recorder),
            start: at,
            scale,
            receipted_qpc: None,
        });
        self.painter.want_tick();
    }

    /// Stops the line without carrying its ink into a release.
    pub(crate) fn stop_line(&mut self) {
        self.painter.set_line(None);
        self.line = None;
        self.points.clear();
    }

    pub(crate) fn on_display(&self, display: DisplayRef) -> bool {
        (self.primary)().is_some_and(|(bounds, _)| bounds == display.0)
    }

    /// Stops the line, taking only what the current host confirmed before the keys came up.
    /// A hold which never had anything to draw needs no host to release an empty trail.
    pub(crate) fn release_line(
        &mut self,
        gesture: GestureId,
        pointer: PhysicalPoint,
        qpc: u64,
    ) -> Option<VisibleTrail> {
        let ink = self.line.as_ref().and_then(|line| {
            let sampler = &line.sampler;
            let (display, scale) = (self.primary)()?;
            if sampler.gesture() != gesture
                || display != sampler.display_bounds()
                || scale.to_bits() != line.scale.to_bits()
                || !display.contains(pointer)
            {
                return None;
            }
            if sampler.line().is_empty() {
                return Some(VisibleTrail {
                    display: DisplayRef(display),
                    path: VisiblePath::default(),
                });
            }
            if line.receipted_qpc.is_none_or(|at| at > qpc) || !self.scales_agree() {
                return None;
            }
            self.painter.visible_hold(gesture)
        });
        self.stop_line();
        ink
    }

    /// Samples the pointer on the tick's clock. Stationary holds still advance their fade.
    fn follow_line(&mut self, now: Instant) -> bool {
        let Some(line) = self.line.as_mut() else {
            return false;
        };
        let Some(point) = (self.cursor)() else {
            self.stop_line();
            return false;
        };
        let sampler = &mut line.sampler;
        if sampler.sample(point, now) && !sampler.timed(line.start, &mut self.points) {
            self.stop_line();
            return false;
        }
        if !sampler.line().is_empty() {
            self.painter.set_hold(HoldLine {
                gesture: sampler.gesture(),
                display: DisplayRef(sampler.display_bounds()),
                start: line.start,
                width: 2.0 * EDGE * shrink(sampler.display()),
                samples: &self.points,
            });
        }
        true
    }

    /// Whether a running line has anything to draw, which keeps the host wanted.
    fn line_drawn(&self) -> bool {
        self.line
            .as_ref()
            .is_some_and(|line| !line.sampler.line().is_empty())
    }

    /// What the host machine is called with now.
    fn terms(&self, now: Instant) -> Terms {
        Terms {
            now,
            behind: self.anchor,
            lease: self.lease,
        }
    }
}

/// The dock as the shared placement keeps drawings clear of it: the pill's corridor with the
/// peek's card, Kumo's square above the card, and the overlay they're drawn in.
fn footprint(g: &DockGeometry) -> Layout {
    Layout {
        dock: g.shapes.bounds(),
        panel: g.shapes.kumo(),
        overlay: g.envelope,
    }
}

impl Driver<'_> {
    /// One of the stage thread's events: the painter settles it, a failed or counted paint is
    /// acknowledged, a tick draws a frame, and a barrier's report asks after an overdue host.
    pub(crate) fn stage(&mut self, event: Event) {
        let now = Instant::now();
        let frames = self.drawings.presenter.frames();
        let taken = self.drawings.painter.take(event, &frames.borrow(), now);
        drop(frames);
        if matches!(taken.report, Some(Report::Frame { .. }))
            && let Some(line) = self.drawings.line.as_mut()
        {
            line.receipted_qpc = self
                .drawings
                .painter
                .hold_receipted()
                .then(|| Os::INPUT_COUNTER.and_then(|read| u64::try_from(read()).ok()))
                .flatten()
                .filter(|&stamp| stamp > 0);
        }
        if taken.counted {
            self.drawings.host.painted();
        }
        if let Some(sent) = taken.restacked
            && self.drawings.restack == Restack::Waiting
        {
            self.drawings.restack = Restack::Sent(sent);
        }
        if let Some(report) = taken.report {
            if matches!(report, Report::Ended { host, .. } if self.drawings.host.tracked() == Some(host))
            {
                self.drawings.stop_line();
            }
            self.receipt(report, now);
        }
        if taken.failed || taken.counted {
            let presented = self.drawings.presented.as_ref().map(Rc::clone);
            if let (Some(presented), Some(Report::Frame { at, .. })) = (&presented, taken.report) {
                presented.answer.set(taken.counted.then_some(at));
            }
            let Ok(()) = owner::ack_paint(self, taken.failed);
            if let Some(presented) = presented {
                presented.answer.set(None);
            }
        }
        match taken.report {
            Some(
                Report::Tick(tick)
                | Report::Frame {
                    tick: Some(tick), ..
                },
            ) => self.frame(tick.at, tick.interval),
            Some(Report::Barrier { .. }) => owner::overdue(self, now),
            Some(Report::Warmed | Report::Stopped { .. }) => self.drawings.warmed = true,
            _ => {}
        }
        if let Some(pose) = taken.presented_pose {
            self.drawings.presented_pose = Some(pose);
        }
    }

    /// The pump's timer for [`Driver::settle`]'s deadline fired: the watchdog fires if its
    /// deadline is past, a painter due that is past asks after an overdue host, and a scale wait
    /// that is past refuses the drawings, again each wait while the scales still disagree.
    pub(crate) fn due(&mut self, now: Instant) {
        if let Some(watchdog) = self.drawings.watchdog.filter(|w| w.deadline <= now) {
            // shortcut: mirror the owner's generation check until it exposes wake admission.
            if let Some(stamps) = &self.drawings.presented
                && self.generation() == watchdog.generation
            {
                stamps.watchdog.set(Some((watchdog.deadline, now)));
                stamps.via.set(paint_stamps::Via::Watchdog);
            }
            let Ok(()) =
                owner::watchdog_fired_at(self, watchdog.deadline, watchdog.generation, now);
            if let Some(stamps) = &self.drawings.presented {
                stamps.via.set(paint_stamps::Via::Other);
            }
        }
        if let Some(due) = self.drawings.painter.next_due().filter(|due| *due <= now) {
            self.drawings.asked = Some(due);
            owner::overdue(self, now);
        }
        if self.drawings.mismatch.is_some_and(|at| at <= now) {
            self.drawings.mismatch = Some(now + SCALE_WAIT);
            owner::refuse(self, now);
        }
    }

    /// Follows the scales at each settle. Losing agreement fences every frame submitted before,
    /// so none counts in the old units, and starts the wait; regaining it ends the wait. Either
    /// way the drawing is painted again once they agree.
    fn follow_scales(&mut self, now: Instant) {
        let drawings = &mut *self.drawings;
        let agree = drawings.scales_agree();
        if agree == drawings.mismatch.is_none() {
            return;
        }
        drawings.mismatch = (!agree).then_some(now + SCALE_WAIT);
        drawings.cut |= !agree;
        drawings.change_pose();
    }

    /// What the pump owes the drawing after each event, in order: the owed cut, so it fences
    /// every later submission; one paint of the committed sample when it changed or the painter
    /// owes one, again after each picture that failed to record, whose refusal can cut; then the
    /// earliest deadline to wake for, the watchdog's or the painter's, none at rest.
    pub(crate) fn settle(&mut self) -> Option<Instant> {
        self.host_turn();
        self.follow_scales(Instant::now());
        let mut failures = 0;
        loop {
            let now = Instant::now();
            let frames = self.drawings.presenter.frames();
            if self.drawings.take_cut() {
                self.drawings.painter.cut(&frames.borrow(), now);
            }
            // A frame in the other scale's units would land in the wrong place: it stays owed.
            if !self.drawings.scales_agree() {
                break;
            }
            let owed = std::mem::take(&mut self.drawings.dirty) || self.drawings.painter.owed();
            // Each failure drops a picture, so a fifth would mean the painter broke its word.
            if !owed || failures > PICTURES {
                break;
            }
            let pass = self
                .drawings
                .painter
                .paint_pose(&frames.borrow(), now, self.drawings.pose);
            drop(frames);
            if !pass.failed {
                break;
            }
            failures += 1;
            let Ok(()) = owner::ack_paint(self, true);
        }
        if !self.drawings.host.awaiting() {
            self.drawings.proved = None;
        }
        self.deadline()
    }

    /// The host's turn before the paint: a refusal a receipt owes, in place of the first sync, or
    /// a sync that refuses when the host can't show the sample; after a refusal, one sync of what
    /// it left. One refusal per settle: a sample still refused is owed to the next.
    fn host_turn(&mut self) {
        if self.link.is_quitting() {
            self.retire_last();
        }
        let refused = std::mem::take(&mut self.drawings.refuse) || self.sync_host().is_err();
        if refused {
            owner::refuse(self, Instant::now());
            self.drawings.refuse = self.sync_host().is_err();
        }
    }

    /// Opens the host for the latest sample if it has something to paint, and retires it if not.
    fn sync_host(&mut self) -> Result<(), HostError> {
        let Some(mut sample) = self.drawings.sample else {
            return Ok(());
        };
        let drawings = &mut *self.drawings;
        sample.visible |= drawings.line_drawn();
        let terms = drawings.terms(Instant::now());
        let frames = drawings.presenter.frames();
        let port = &mut HostDriver(&mut drawings.painter, &mut drawings.bound);
        drawings.host.sync(port, &frames, sample, terms)
    }

    /// One of the stage's reports for the host: its receipts go to the host machine, and one that
    /// leaves the drawing unshowable owes a refusal.
    fn receipt(&mut self, report: Report, now: Instant) {
        let drawings = &mut *self.drawings;
        if matches!(
            report,
            Report::Opened { .. }
                | Report::Ended { .. }
                | Report::Stopped { .. }
                | Report::Visibility { .. }
        ) {
            drawings.presented_pose = None;
        }
        let terms = drawings.terms(now);
        let frames = drawings.presenter.frames();
        let host = &mut drawings.host;
        let port = &mut HostDriver(&mut drawings.painter, &mut drawings.bound);
        let done = match report {
            Report::Opened {
                host: opened,
                result,
                ..
            } => {
                let opened_as = result.map_or_else(
                    |failure| Opened::Failed { gone: failure.gone },
                    |opened| Opened::Shown(opened.excluded),
                );
                let done = host.opened(port, &frames, opened, opened_as, terms);
                if let (Ok(shown), Some(tracked)) = (result, host.tracked())
                    && tracked == opened
                {
                    drawings.host_scale = Some((opened, shown.scale));
                }
                done
            }
            Report::Retired {
                host: retired,
                gone,
                ..
            } => host.retired(port, retired, gone, terms),
            Report::Ended { host: ended, .. } => host.ended(port, &frames, ended, terms),
            Report::Restacked {
                request,
                host: placed,
                stack,
            } if drawings.restack == Restack::Sent(request) => {
                drawings.restack = Restack::None;
                if stack == Stack::Wrong {
                    host.ended(port, &frames, placed, terms)
                } else {
                    Ok(())
                }
            }
            Report::Stopped {
                host: stopped,
                gone,
            } => {
                host.stopped(port, &frames, stopped, gone, terms);
                Err(HostError::Lost)
            }
            Report::Excluded {
                request,
                host: covered,
                lease,
                ok,
            } => {
                host.excluded(port, &frames, covered, lease, ok, terms);
                let reply = if ok { Reply::Done } else { Reply::Failed };
                answer(&mut drawings.covers.exclude, request, reply, port.1);
                Ok(())
            }
            Report::Restored { request, ok, .. } => {
                let reply = if ok { Reply::Done } else { Reply::Failed };
                answer(&mut drawings.covers.restore, request, reply, port.1);
                Ok(())
            }
            _ => Ok(()),
        };
        drawings.refuse |= done.is_err();
    }

    /// The stage's route ended: the renderer opens no host again, and every drawing, a pending one
    /// included, is refused at the next settle. After a `Stopped` it finds nothing more to refuse.
    pub(crate) fn stage_ended(&mut self) {
        let drawings = &mut *self.drawings;
        let terms = drawings.terms(Instant::now());
        let frames = drawings.presenter.frames();
        let port = &mut HostDriver(&mut drawings.painter, &mut drawings.bound);
        drawings.host.stopped(port, &frames, None, false, terms);
        drawings.refuse = true;
        drawings.warmed = true;
    }

    /// The dock's last confirmed placement pass named `anchor`, or none is confirmed: a host opening
    /// or open is placed behind the new anchor, and an older restack's receipt no longer counts.
    pub(crate) fn anchored(&mut self, anchor: Option<Anchor>) {
        let drawings = &mut *self.drawings;
        drawings.anchor = anchor.map(|anchor| anchor.0);
        drawings.restack = Restack::None;
        if let (Some(behind), Some(host)) = (drawings.anchor, drawings.host.tracked()) {
            drawings.restack = drawings
                .painter
                .restack(host, behind)
                .map_or(Restack::Waiting, Restack::Sent);
        }
    }

    /// The dock settled at `g`: drawings take the free stage beside it, in its scale's units, and
    /// a changed stage is drawn again. A drag preview isn't a placement, so it moves nothing.
    pub(crate) fn docked(&mut self, g: DockGeometry) {
        if g.preview.is_some() {
            return;
        }
        if self.drawings.panel_site() != Some(g.panel_site()) {
            self.drawings.change_pose();
        }
        self.drawings.dock = Some(g);
        if self.drawings.reserved_panel == g.panel && g.panel.is_some() {
            self.drawings.reserved_panel = None;
        }
        if self.restage() {
            owner::draw_changed(self);
        }
    }

    pub(crate) fn reserve_panel(&mut self, opening: Option<u64>) {
        if self.drawings.reserved_panel != opening {
            self.drawings.reserved_panel = opening;
            if opening.is_none() && self.drawings.dock.is_some_and(|g| g.panel.is_none()) {
                self.drawings.placed = None;
            }
            if self.restage() {
                owner::draw_changed(self);
            }
        }
    }

    /// Gives the presenter the free stage beside the dock's last settled placement, keeping the
    /// last one while it shows a drawing and still fits; whether the presenter's stage changed.
    fn restage(&mut self) -> bool {
        let drawings = &mut *self.drawings;
        let Some(g) = drawings.dock else {
            return false;
        };
        let shown = drawings
            .placed
            .filter(|_| drawings.presenter.holds_scenes());
        let panel = g
            .panel
            .or(drawings.reserved_panel)
            .map(|_| g.shapes.panel().rect);
        let placed = settle(shown, g.area.work, footprint(&g), g.scale, panel);
        drawings.placed = Some(placed);
        drawings.presenter.set_stage(placed.stage())
    }

    /// The quit began: the host is retired for the last time, and `proved` is held until its
    /// proof, so the quit can wait for it.
    pub(crate) fn quit(&mut self, proved: Sender<()>) {
        self.drawings.quitting = true;
        self.retire_last();
        self.drawings.proved = self.drawings.host.awaiting().then_some(proved);
    }

    /// Retires the host for the last time; again changes nothing.
    fn retire_last(&mut self) {
        let drawings = &mut *self.drawings;
        let terms = drawings.terms(Instant::now());
        let frames = drawings.presenter.frames();
        let port = &mut HostDriver(&mut drawings.painter, &mut drawings.bound);
        drawings.host.quit(port, &frames, terms);
    }

    /// The watchdog's deadline, the scale wait's or the painter's next due, whichever is first. A
    /// due already asked and still standing is left out, so the pump never wakes for it again; a
    /// closed painter has none.
    fn deadline(&self) -> Option<Instant> {
        let painter = &self.drawings.painter;
        let due = (!painter.closed())
            .then(|| painter.next_due())
            .flatten()
            .filter(|due| Some(*due) != self.drawings.asked);
        let watchdog = self.drawings.watchdog.map(|watchdog| watchdog.deadline);
        watchdog
            .into_iter()
            .chain(self.drawings.mismatch)
            .chain(due)
            .min()
    }

    /// One tick, its refresh due `at`: the line's sample at that time and a frame, and another
    /// tick while the line runs or the drawing moves.
    fn frame(&mut self, at: Instant, refresh: Option<Duration>) {
        let line = self.drawings.follow_line(at);
        let now = Instant::now();
        if let Some(stamps) = &self.drawings.presented {
            stamps.via.set(paint_stamps::Via::Frame(at, now));
        }
        let wanted = owner::frame_at(self, now, refresh);
        if let Some(stamps) = &self.drawings.presented {
            stamps.via.set(paint_stamps::Via::Other);
        }
        if !(line || matches!(wanted, Ok(true))) || !self.arm_frame() {
            self.drawings.frames.idle();
        }
    }
}

#[cfg(test)]
#[path = "drawing_tests.rs"]
pub(crate) mod tests;
