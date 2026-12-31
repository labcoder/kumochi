//! The stage thread: what it holds, one turn of it, and the guard that ends it. It is portable:
//! the window, the wake and the timer come from `platform`, and every rule about time takes its
//! clock from the caller (docs/development/render.md).

use std::{
    ops::ControlFlow,
    sync::{Arc, mpsc::TryRecvError},
    thread,
    time::{Duration, Instant},
};

use kumochi_protocol::message::{LeaseGeneration, MAX_VISIBLE_SCENES, SceneId};

use super::{
    BuildInput, Built, Card, Control, Cursor, Event, EventSink, Failure, FrameBuf, GeometryId, Gpu,
    GpuFailure, HoldPaint, HostEnd, HostFailure, HostId, Inbox, Mesh, Open, OpenFailure, Opened,
    Outcome, Page, Part, Raster, Record, Report, RequestId, Shape, Sheet, Show, Stack, Submission,
    Surface, Swap, Tick, View, Visibility, Warm, extent,
    platform::{GIVE_BACK, Signal, Timer, Window, Woke, dispatch, refresh, wait},
    ring,
    show::Geometry,
};
use crate::limits::{
    GIVE_BACK_AFTER, GPU_BUDGET, MAX_IN_FLIGHT, MAX_LABEL_SCALE, PICTURES, UPLOADED, WARM_IDLE,
};

/// What a turn leaves for the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// A frame was taken: look again before waiting.
    Again,
    /// Nothing is left to take: wait until the instant, or the signal.
    Idle(Option<Instant>),
    /// The owner is gone or the route failed: leave.
    End,
}

/// The one host the stage holds, until its window is proved gone.
struct Live {
    id: HostId,
    window: Window,
    surface: Option<Surface>,
    cover: Option<Cover>,
    ended: bool,
    /// Hidden once a present found the window so, until a turn reads it visible; it counts only
    /// while the host hasn't ended.
    visibility: Visibility,
}

/// What a present came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presented {
    /// Direct3D took the image.
    Shown,
    /// The window can't be seen, so nothing was taken: not a loss, and the host stands.
    Hidden,
    /// Nothing was taken, or the device failed: the host ends.
    Failed,
}

/// The lease a window is kept out of capture under, and the affinity the cover replaced. It has
/// no `Debug`: the affinity is the window's.
#[derive(Clone, Copy)]
struct Cover {
    lease: LeaseGeneration,
    prior: u32,
}

/// What a batch's build left: the parts taken, the geometry whose part failed, and whether the
/// device failed under an upload.
struct Took {
    taken: u32,
    failed: Option<(GeometryId, Failure)>,
    lost: bool,
}

/// A step the stage takes on the device or the window, as a test reads it back.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Present,
    Upload,
    Raster,
    Line,
    Cover,
    Show,
    Hide,
    Release,
    Destroy,
    GiveBack,
}

/// A test's change to the window, and the step it is made at.
#[cfg(test)]
type Hook = (Step, fn(&Window));

#[cfg(test)]
thread_local! {
    /// The steps this thread's stage took, recorded only once a test sets it.
    pub(crate) static TRACE: std::cell::RefCell<Option<Vec<Step>>> =
        const { std::cell::RefCell::new(None) };
    /// A test's one change to the window: after its show, just before its cover or hide, or
    /// between a present's two reads of whether it can be seen.
    pub(crate) static HOOK: std::cell::Cell<Option<Hook>> =
        const { std::cell::Cell::new(None) };
    #[cfg(windows)]
    pub(crate) static RETIRE_WAIT: std::cell::Cell<Option<Instant>> =
        const { std::cell::Cell::new(None) };
    /// A test's word that the window can't be seen, in place of its own read.
    pub(crate) static HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's next present answers `NoImage` without presenting, as a surface with no image.
    pub(crate) static NO_IMAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The geometries this thread's stage gave back because no list names them, for a test's
    /// clock to read.
    pub(crate) static RELEASED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn step(step: Step) {
    TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            trace.push(step);
        }
    });
}

/// The label raster: made on warm or the first label; unavailability lasts for the stage.
enum Labels {
    Unmade,
    Ready(Box<Raster>),
    Refused,
}

/// Everything the stage thread owns. Fields drop in this order: the host and the geometries
/// before the device, and the route and the queues last.
pub(crate) struct Stage {
    live: Option<Live>,
    /// The retire's receipt is due only once the window proof settles.
    retiring: Option<RequestId>,
    slots: [Option<Built>; UPLOADED],
    gpu: Option<Gpu>,
    /// How the stage opens its device: the system's choice, or the software adapter for a stage
    /// a test lent that adapter's device.
    open: fn(u64) -> Result<Gpu, GpuFailure>,
    show: Show,
    mesh: Mesh,
    /// The mesh for the backing cards, apart from the pictures' so a card never waits on an
    /// unfinished geometry, reserved only for one card set.
    plates: Mesh,
    /// The revision of the hold's line the device's slot holds, cleared or built.
    line: Option<u64>,
    /// The backing cards the device's slot holds.
    backings: [Option<Card>; MAX_VISIBLE_SCENES],
    sheet: Sheet,
    raster: Labels,
    /// The family labels are shaped in, the measure's.
    family: String,
    wanted: Option<Tick>,
    /// Until when the owner's warm holds the device and the raster with no host: [`WARM_IDLE`]
    /// past the last warm or the last host, whichever is later. None while cold.
    warm: Option<Instant>,
    /// Whether the stage held a device since it last timed a give-back.
    used: bool,
    /// When to ask the system to take back what the last device freed.
    give_back: Option<Instant>,
    slept: bool,
    cut_short: bool,
    sink: Box<dyn EventSink>,
    inbox: Inbox,
    signal: Arc<Signal>,
    timer: Timer,
}

/// The thread's body: turns until the owner is gone, the route fails or the wait does. Dropping
/// the stage runs the guard.
pub(crate) fn run(inbox: Inbox, sink: Box<dyn EventSink>, signal: Arc<Signal>, family: String) {
    let Some(timer) = Timer::new() else {
        // With no timer nothing could be due on time, so the thread stops with nothing made; a
        // route that refuses this last event has nothing left to be told.
        let stopped = Report::Stopped {
            host: None,
            gone: true,
        };
        drop(sink.post(Event::report(&inbox, stopped)));
        return;
    };
    let mut stage = Stage::new(inbox, sink, signal, timer, family);
    loop {
        match stage.turn(&Instant::now) {
            Turn::Again => {}
            Turn::Idle(due) => {
                if stage.sleep(due, Instant::now()).is_none() {
                    break;
                }
            }
            Turn::End => break,
        }
    }
}

impl Stage {
    pub(crate) fn new(
        inbox: Inbox,
        sink: Box<dyn EventSink>,
        signal: Arc<Signal>,
        timer: Timer,
        family: String,
    ) -> Self {
        Self {
            live: None,
            retiring: None,
            slots: [const { None }; UPLOADED],
            gpu: None,
            open: Gpu::open,
            show: Show::new(),
            mesh: Mesh::new(),
            plates: Mesh::cards(),
            line: None,
            backings: [None; MAX_VISIBLE_SCENES],
            sheet: Sheet::new(),
            raster: Labels::Unmade,
            family,
            wanted: None,
            warm: None,
            used: false,
            give_back: None,
            slept: false,
            cut_short: false,
            sink,
            inbox,
            signal,
            timer,
        }
    }

    /// Arms the timer for `due` and waits, on the device's watch too while one is held; what
    /// woke it, or none when the wait failed.
    pub(crate) fn sleep(&mut self, due: Option<Instant>, now: Instant) -> Option<Woke> {
        self.timer.arm(due, now);
        self.slept = true;
        wait(
            &self.signal,
            &mut self.timer,
            self.gpu.as_ref().map(Gpu::watch),
        )
    }

    /// One turn: the thread's messages, the owner's warm wish and a warm that ran out, every control
    /// in the order sent, a hidden host's present once it reads visible, the holds that ran out,
    /// then at most one frame while the device has room for it, then a tick that is due with no
    /// frame to ride, then one read of the device before the wait.
    pub(crate) fn turn(&mut self, clock: &impl Fn() -> Instant) -> Turn {
        self.messages();
        if let Some(until) = self.finish_retire(clock) {
            return Turn::Idle(Some(until));
        }
        if let Some(wish) = self.inbox.take_warm() {
            self.warm(clock(), wish);
        }
        if self.warm.is_some() {
            self.cool(clock());
        }
        while !self.cut_short {
            match self.inbox.control() {
                Ok(Control::Barrier {
                    request,
                    keep,
                    swap,
                }) => self.barrier(request, &keep, swap, clock),
                Ok(Control::Open {
                    request,
                    host,
                    open,
                }) => self.open(request, host, open),
                Ok(Control::Restack { request, host, to }) => self.restack(request, host, to),
                Ok(Control::Exclude {
                    request,
                    host,
                    lease,
                }) => self.exclude(request, host, lease),
                Ok(Control::Restore {
                    request,
                    host,
                    lease,
                }) => self.restore(request, host, lease),
                Ok(Control::Retire { request, host }) => {
                    self.retire(request, host);
                    if let Some(until) = self.finish_retire(clock) {
                        return Turn::Idle(Some(until));
                    }
                }
                Ok(Control::Tick) => self.want(clock()),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Turn::End,
            }
        }
        self.reveal();
        if !self.cut_short && self.show.expire(clock()) {
            match self.redraw() {
                Some(Presented::Failed) => self.end(HostEnd::Device),
                Some(Presented::Shown | Presented::Hidden) | None => {}
            }
        }
        #[cfg(test)]
        let flying = self.gpu.as_ref().map_or(0, Gpu::in_flight);
        let full = !self.cut_short && self.full();
        #[cfg(test)]
        count::turned(flying, u64::from(full));
        if !self.cut_short
            && !full
            && let Ok(submission) = self.inbox.frame()
        {
            self.frame(submission, clock);
            return if self.cut_short {
                Turn::End
            } else {
                Turn::Again
            };
        }
        if !self.cut_short {
            self.tick(clock());
            self.observe();
            self.give_back(clock);
        }
        if self.cut_short {
            return Turn::End;
        }
        let retry = full.then(|| clock() + Duration::from_millis(1));
        let due = [
            self.wanted.filter(|_| !self.hidden()).map(|tick| tick.at),
            self.show.next_expiry(),
            retry,
            self.warm.filter(|_| !self.held()),
            self.give_back.filter(|_| self.let_go()),
        ];
        Turn::Idle(due.into_iter().flatten().min())
    }

    /// Whether the device still has [`MAX_IN_FLIGHT`] submissions unretired after one poll, so
    /// the turn takes no frame and drops nothing. A poll that finds the device lost ends the host.
    fn full(&mut self) -> bool {
        let Some(gpu) = self
            .gpu
            .as_mut()
            .filter(|gpu| gpu.in_flight() >= MAX_IN_FLIGHT)
        else {
            return false;
        };
        let polled = gpu.poll();
        let full = gpu.in_flight() >= MAX_IN_FLIGHT;
        if polled.is_err() {
            self.end(HostEnd::Device);
            return false;
        }
        full
    }

    /// Reads the device as the turn goes idle, after any frame's answer: the read that proves
    /// its rest, or finds it lost with nothing sent. A loss ends the host. Rest proved only now,
    /// as after an open whose refused configure had handed work, reaps a device no host holds.
    fn observe(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let unproved = !gpu.rested();
        let read = gpu.observe();
        let proved = unproved && gpu.rested();
        if read.is_err() {
            self.end(HostEnd::Device);
            self.shed();
        } else if proved {
            self.reap();
        }
    }

    /// Drops a device lost at rest with no surface left on it, or a stranded one once the stage
    /// holds no surface of it, which the drop retains; the next open makes a new one. Every
    /// geometry is back by then: a host's end and a retire give them up first.
    fn shed(&mut self) {
        let bare = self.bare();
        if self
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.spent() || (bare && gpu.stranded()))
        {
            self.gpu = None;
        }
    }

    /// Whether the stage holds no surface: no host, or one whose surface was given back.
    fn bare(&self) -> bool {
        self.live.as_ref().is_none_or(|live| live.surface.is_none())
    }

    /// Dispatches this thread's messages, with a host or without. A host whose window went, or
    /// whose display no longer reads as it opened, ends here. The display is read only on a
    /// change the window noted, or once after a wait, as a backstop.
    fn messages(&mut self) {
        let seen = dispatch();
        let slept = std::mem::take(&mut self.slept);
        let Some(live) = &self.live else {
            return;
        };
        if seen.gone {
            self.end(HostEnd::Window);
        } else if !live.ended && (seen.display || slept) && live.window.moved() {
            self.end(HostEnd::Display);
        }
    }

    /// Hands a report with no lease to the route.
    fn post(&mut self, report: Report) {
        let event = Event::report(&self.inbox, report);
        self.deliver(event);
    }

    /// Hands an event to the route. A route that refuses one is never tried again, and the stage
    /// stops acting.
    fn deliver(&mut self, event: Event) {
        if !self.cut_short && self.sink.post(event).is_err() {
            self.cut_short = true;
        }
    }

    fn open(&mut self, request: RequestId, host: HostId, open: Open) {
        // The handle opens only once the last host is proved gone, so this answers what it leaves.
        let result = match self.live {
            Some(_) => Err(OpenFailure {
                kind: HostFailure::Window,
                gone: false,
            }),
            None => self.make(host, open),
        };
        self.reap();
        self.post(Report::Opened {
            request,
            host,
            result,
        });
    }

    /// The window and its visual, the device if there is none, the surface at the display's
    /// size, then `ready`. A failure destroys what was made and says whether a window is left;
    /// nothing was drawn to it.
    fn make(&mut self, id: HostId, open: Open) -> Result<Opened, OpenFailure> {
        self.mesh.reserve();
        self.plates.reserve();
        let window = Window::open()?;
        let mut opened = window.opened();
        let Ok(surface) = self.surface(&window, opened.size) else {
            return Err(self.refuse(id, window, HostFailure::Device));
        };
        let cover = match ready(&window, open) {
            Ok(cover) => cover,
            Err(kind) => {
                #[cfg(test)]
                step(Step::Destroy);
                let failure = self.refuse(id, window, kind);
                #[cfg(test)]
                step(Step::Release);
                self.release(surface);
                return Err(failure);
            }
        };
        opened.excluded = cover.map(|cover| cover.lease);
        self.live = Some(Live {
            id,
            window,
            surface: Some(surface),
            cover,
            ended: false,
            visibility: Visibility::Visible,
        });
        Ok(opened)
    }

    /// Destroys the window of a failed open and reads it once. A window that isn't gone stays
    /// held, ended, so a retire and the guard act on it and no other opens beside it.
    fn refuse(&mut self, id: HostId, mut window: Window, kind: HostFailure) -> OpenFailure {
        let gone = window.destroy();
        if !gone {
            self.live = Some(Live {
                id,
                window,
                surface: None,
                cover: None,
                ended: true,
                visibility: Visibility::Visible,
            });
        }
        OpenFailure { kind, gone }
    }

    /// A surface on the kept device, or on a new one. A kept device lost at rest is dropped
    /// first, while its proof still stands: a configure would hand it work and fail, and the
    /// device would then be retained instead of torn down.
    fn surface(&mut self, window: &Window, size: [u32; 2]) -> Result<Surface, GpuFailure> {
        self.shed();
        let gpu = match &mut self.gpu {
            Some(gpu) => gpu,
            gpu => {
                let made = (self.open)(GPU_BUDGET)?;
                self.used = true;
                gpu.insert(made)
            }
        };
        gpu.surface(window.visual(), size)
    }

    /// Gives a surface back through the device, the one way that doesn't pin it, then drops a
    /// device that was lost at rest, or one the release left stranded. A forgotten surface needs
    /// no report: the host has ended. There is one device per stage, so no other device's
    /// surface reaches here.
    fn release(&mut self, surface: Surface) {
        if let Some(gpu) = &mut self.gpu {
            drop(gpu.release_surface(surface));
        }
        self.shed();
    }

    /// Once an open or a retire has settled what holds a host, drops a device no host holds:
    /// lost at rest, or healthy at rest with no surface or geometry on it, so a stage with no
    /// host holds no device and the next open makes a new one; a stage held warm keeps a healthy
    /// one. A stranded device goes once the stage holds no surface of it, and its drop retains
    /// it. A healthy device whose rest isn't proved stays. With no host and no warm, the mesh's
    /// reservations and a made label raster go too, whatever the device does; the next open makes
    /// them again, and a refused raster stays refused.
    fn reap(&mut self) {
        let unheld = self.warm.is_none() && !self.held();
        let bare = self.bare();
        self.gpu
            .take_if(|gpu| gpu.spent() || (unheld && gpu.unused()) || (bare && gpu.stranded()));
        if unheld {
            self.mesh.release();
            self.plates.release();
            if let Labels::Ready(_) = self.raster {
                self.raster = Labels::Unmade;
            }
        }
    }

    /// Makes the device and the label raster ahead of an open, about 300 ms of device the first
    /// frame would wait for (docs/development/render.md), and keeps them [`WARM_IDLE`] past `now`
    /// or the last host. Every warm makes a device the stage lacks, one lost or never made; only a
    /// warm from cold makes the raster and reports. A device that can't be made now is left to the
    /// next warm or open, which makes a new one or reports why.
    fn warm(&mut self, now: Instant, wish: Warm) {
        let cold = self.warm.replace(now + WARM_IDLE).is_none();
        self.shed();
        if self.gpu.is_none() {
            self.gpu = (self.open)(GPU_BUDGET).ok();
            self.used |= self.gpu.is_some();
        }
        if cold {
            self.make_raster();
            self.post(Report::Warmed);
        }
        if let Warm::Hold(image) = wish
            && let Some(gpu) = &mut self.gpu
        {
            let surface = self.live.as_ref().and_then(|live| live.surface.as_ref());
            if let Err(GpuFailure::Lost | GpuFailure::Poisoned) =
                gpu.prepare_hold_mask(image, surface)
            {
                self.shed();
            }
        }
    }

    /// Moves a warm stage's end while a host or a geometry holds the device. Once the end passes
    /// with neither, the stage is cold, and the device, the mesh's reservations and the raster go
    /// as at a cold stage's last host.
    fn cool(&mut self, now: Instant) {
        if self.held() {
            self.warm = Some(now + WARM_IDLE);
        } else if self.warm.is_some_and(|until| until <= now) {
            self.warm = None;
            self.reap();
        }
    }

    /// Once the stage has let its device go, however it went, asks the system one time to take
    /// back the memory that freed, [`GIVE_BACK_AFTER`] past the turn that let it go. A stage in
    /// use again by then doesn't ask; its next let-go is timed anew.
    fn give_back(&mut self, clock: &impl Fn() -> Instant) {
        let Some(ask) = GIVE_BACK.filter(|_| self.let_go()) else {
            return;
        };
        if std::mem::take(&mut self.used) {
            self.give_back = Some(clock() + GIVE_BACK_AFTER);
        } else if self.give_back.take_if(|at| *at <= clock()).is_some() {
            #[cfg(test)]
            step(Step::GiveBack);
            ask();
        }
    }

    /// Whether the stage holds no device and nothing holds it warm.
    fn let_go(&self) -> bool {
        self.gpu.is_none() && self.warm.is_none() && !self.held()
    }

    /// Whether a host or an uploaded geometry holds the device.
    fn held(&self) -> bool {
        self.live.is_some() || self.slots.iter().any(Option::is_some)
    }

    /// Tries to make an unmade label raster. A refused initial clear leaves it unmade.
    fn make_raster(&mut self) {
        if matches!(self.raster, Labels::Unmade) {
            #[cfg(test)]
            step(Step::Raster);
            match Raster::new(&self.family) {
                Ok(raster) => self.raster = Labels::Ready(Box::new(raster)),
                Err(error) if !error.retryable() => self.raster = Labels::Refused,
                Err(_) => {}
            }
        }
    }

    /// Places the held host again; any other host, or an ended one, reads `Wrong` untouched.
    fn restack(&mut self, request: RequestId, host: HostId, to: Open) {
        let stack = match &self.live {
            Some(live) if live.id == host && !live.ended => live.window.place(to.behind),
            _ => Stack::Wrong,
        };
        self.post(Report::Restacked {
            request,
            host,
            stack,
        });
    }

    /// Keeps the held host out of capture under `lease`, keeping the affinity it replaced. Covered
    /// already under that lease is a yes that keeps the first prior; under another lease, or for
    /// a host that isn't held or has ended, a no that touches nothing. A cover the window may
    /// hold with its prior not put back is a no that keeps the prior, so a restore can.
    fn exclude(&mut self, request: RequestId, host: HostId, lease: LeaseGeneration) {
        let ok = match &mut self.live {
            Some(live) if live.id == host && !live.ended => {
                if let Some(cover) = live.cover {
                    cover.lease == lease
                } else {
                    let (prior, ok) = match exclude(&live.window) {
                        Ok(prior) => (Some(prior), true),
                        Err(unsure) => (unsure, false),
                    };
                    live.cover = prior.map(|prior| Cover { lease, prior });
                    ok
                }
            }
            _ => false,
        };
        self.post(Report::Excluded {
            request,
            host,
            lease,
            ok,
        });
    }

    /// Puts back the affinity the held host's cover under `lease` replaced. With no cover under
    /// that lease, nothing of it is on the window, so it answers yes and touches nothing: an older
    /// lease's late restore never uncovers a newer one. A restore that doesn't read back keeps the
    /// cover, so it can be asked again.
    fn restore(&mut self, request: RequestId, host: HostId, lease: LeaseGeneration) {
        let ok = match &mut self.live {
            Some(live) if live.id == host => match live.cover {
                Some(cover) if cover.lease == lease => {
                    let restored = live.window.restore(cover.prior);
                    if restored {
                        live.cover = None;
                    }
                    restored
                }
                _ => true,
            },
            _ => true,
        };
        self.post(Report::Restored {
            request,
            host,
            lease,
            ok,
        });
    }

    /// A retire for a host the stage holds no window for touches nothing and answers gone.
    fn retire(&mut self, request: RequestId, host: HostId) {
        if let Some(mut live) = self.live.take_if(|live| live.id == host) {
            self.prepare_teardown(&mut live);
            #[cfg(test)]
            step(Step::Destroy);
            self.live = Some(live);
            self.retiring = Some(request);
        } else {
            self.retired(request, host, true);
        }
    }

    /// Takes the final proof without waiting on the platform. Until then the closed host keeps
    /// its slot and the next control waits behind this one.
    fn finish_retire(&mut self, clock: &impl Fn() -> Instant) -> Option<Instant> {
        let request = self.retiring?;
        let live = self.live.as_mut().expect("a pending retire owns its host");
        let host = live.id;
        #[cfg(all(test, windows))]
        if let Some(until) = RETIRE_WAIT.get() {
            return Some(until);
        }
        let gone = match live.window.retire(clock()) {
            ControlFlow::Continue(until) => return Some(until),
            ControlFlow::Break(gone) => gone,
        };
        self.retiring = None;
        if gone {
            self.live = None;
        }
        self.retired(request, host, gone);
        None
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the retire receipt carries the platform's yes-or-no proof"
    )]
    fn retired(&mut self, request: RequestId, host: HostId, gone: bool) {
        self.reap();
        self.post(Report::Retired {
            request,
            host,
            gone,
        });
    }

    /// Blanks and hides before giving the geometries and the surface back. A failed blank or
    /// hide destroys the window before the release, the strongest blank there is, so nothing
    /// stays on screen through the release's wait.
    fn prepare_teardown(&mut self, live: &mut Live) {
        live.ended = true;
        if !live.window.visual().blank() || !hide(&live.window) {
            #[cfg(test)]
            step(Step::Destroy);
            live.window.destroy();
        }
        self.give_up();
        if let Some(surface) = live.surface.take() {
            #[cfg(test)]
            step(Step::Release);
            self.release(surface);
        }
    }

    /// The host ends unasked, once: blank, hide, give up its geometries and lists, then `Ended`. A
    /// failed blank or hide destroys the window; the surface waits for the retire.
    fn end(&mut self, why: HostEnd) {
        let Some(live) = self.live.as_mut().filter(|live| !live.ended) else {
            return;
        };
        live.ended = true;
        if !live.window.visual().blank() || !hide(&live.window) {
            #[cfg(test)]
            step(Step::Destroy);
            live.window.destroy();
        }
        let host = live.id;
        self.give_up();
        self.post(Report::Ended { host, why });
    }

    /// Every geometry goes back to the device, both lists empty and the unfinished mesh and
    /// label sheet are dropped.
    fn give_up(&mut self) {
        self.show.clear();
        self.cancel_build();
        self.release_unneeded();
        self.line = None;
        self.backings = [None; MAX_VISIBLE_SCENES];
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.clear_line();
            gpu.clear_backing();
        }
    }

    /// Drops the unfinished build, the mesh's and its labels together, so neither keeps a part
    /// the other dropped: at a host's end, at a barrier and when a part fails.
    fn cancel_build(&mut self) {
        self.mesh.cancel();
        self.sheet.cancel();
        self.wipe_labels();
    }

    /// Forgets every placement and retires a page that may still hold ink.
    fn wipe_labels(&mut self) {
        self.sheet.wipe();
        if let Labels::Ready(raster) = &mut self.raster
            && !raster.wipe()
        {
            self.raster = Labels::Unmade;
        }
    }

    /// Places and draws the labels of `part`, which the mesh has just taken, making the raster
    /// at the first label. Without a raster every label answers `Label`.
    fn labels(&mut self, batch: &BuildInput, part: Part<'_>, scale: f32) -> Result<(), Failure> {
        let texts = part
            .objects
            .iter()
            .filter_map(|object| batch.shapes(object))
            .flatten()
            .any(|shape| matches!(shape, Shape::Text { .. }));
        if texts {
            self.make_raster();
        }
        match &mut self.raster {
            Labels::Ready(raster) => raster.extend(&mut self.sheet, batch, part, scale),
            _ => self
                .sheet
                .extend(batch, part, |_, _, _| Err(Failure::Label)),
        }
    }

    /// Every queued frame is answered `Dropped` before the receipt, so none is drawn after it.
    /// Then the unfinished mesh and label sheet are dropped, the keep-list and the swap cut the
    /// shown list, and the cut is presented. With no host to draw to nothing is presented, so
    /// `cleared` is false; a hidden host shows nothing, so it is true, and the cut is presented
    /// once the host reads visible.
    fn barrier(
        &mut self,
        request: RequestId,
        keep: &[Option<SceneId>; PICTURES],
        swap: Option<Swap>,
        clock: &impl Fn() -> Instant,
    ) {
        while !self.cut_short
            && let Ok(submission) = self.inbox.frame()
        {
            self.drop_frame(submission, clock());
        }
        self.cancel_build();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.clear_live_hold();
        }
        self.show.keep(keep, swap, clock());
        let (cleared, failed) = match self.redraw() {
            Some(Presented::Shown | Presented::Hidden) => (true, false),
            Some(Presented::Failed) => (false, true),
            None => (false, false),
        };
        self.post(Report::Barrier { request, cleared });
        if failed {
            self.end(HostEnd::Device);
        }
    }

    /// The host frames can be drawn to: live, not ended, with a surface on a device.
    fn drawing(&self) -> Option<HostId> {
        self.live
            .as_ref()
            .filter(|live| !live.ended && live.surface.is_some() && self.gpu.is_some())
            .map(|live| live.id)
    }

    /// Presents the shown list to the host when it can be drawn to, then gives back the
    /// geometries no list names. What the present came to; none with no host to draw to.
    fn redraw(&mut self) -> Option<Presented> {
        let shown = self.drawing().map(|_| self.present(Show::shown));
        self.release_unneeded();
        shown
    }

    /// Presents the list `pick` chooses with exactly the geometries it draws from. A host found
    /// hidden is marked so, and the owner told once.
    fn present(&mut self, pick: fn(&Show) -> &FrameBuf) -> Presented {
        let presented = self.present_list(pick);
        if presented == Presented::Hidden {
            self.note(Visibility::Hidden);
        }
        presented
    }

    /// Presents the list unless the window reads hidden first. An image refused while it reads
    /// hidden after is `Hidden` too: the system gives no image to a window it doesn't show.
    fn present_list(&mut self, pick: fn(&Show) -> &FrameBuf) -> Presented {
        #[cfg(test)]
        step(Step::Present);
        let Self {
            live,
            slots,
            gpu,
            plates,
            backings,
            show,
            ..
        } = self;
        let (Some(live), Some(gpu)) = (live.as_ref(), gpu.as_mut()) else {
            return Presented::Failed;
        };
        let Some(surface) = &live.surface else {
            return Presented::Failed;
        };
        if !visible(&live.window) {
            return Presented::Hidden;
        }
        #[cfg(test)]
        hook(Step::Present, &live.window);
        #[cfg(test)]
        if NO_IMAGE.take() {
            return answered(Some(GpuFailure::NoImage), &live.window);
        }
        let list = pick(show);
        // The slot holds exactly the cards of the list about to draw: never one of a picture
        // that left, and none of a candidate that wasn't adopted.
        let wanted = list.backings();
        if *backings != wanted {
            if wanted.iter().all(Option::is_none) {
                gpu.clear_backing();
                *backings = wanted;
            } else if let Ok(ranges) = plates.hold_backing(wanted.iter().flatten().copied())
                && gpu.write_backing(plates, &ranges).is_ok()
            {
                *backings = wanted;
            } else {
                // A card the device can't take fails this present rather than drawing without
                // it: nothing silently loses its backing.
                gpu.clear_backing();
                *backings = [None; MAX_VISIBLE_SCENES];
                return Presented::Failed;
            }
        }
        let view = View {
            origin: [0.0; 2],
            scale: live.window.opened().scale,
        };
        let mut named = slots.iter().flatten().filter(|built| {
            list.pictures()
                .iter()
                .any(|picture| picture.geometry == built.geometry())
        });
        // shortcut: wgpu allocates inside every present (A2 counts 74 allocations and 43 frees a
        // frame on wgpu 29.0.4, not recounted on 30.0.2), and stages a changed hold line's writes in
        // its own memory, so a frame isn't allocation-free; recount A2 on each wgpu upgrade.
        let Some(first) = named.next() else {
            return answered(gpu.present(surface, list, &[], view).err(), &live.window);
        };
        let mut lent = [first; UPLOADED];
        let mut used = 1;
        for (place, built) in lent[1..].iter_mut().zip(named) {
            *place = built;
            used += 1;
        }
        answered(
            gpu.present(surface, list, &lent[..used], view).err(),
            &live.window,
        )
    }

    /// Whether the held host stands hidden: a present found it so, and it hasn't ended.
    fn hidden(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.visibility == Visibility::Hidden && !live.ended)
    }

    /// The held host was read hidden, or visible again: on a change, the shared state takes it,
    /// and a report names the host unless one is still unsettled. Only a host that stands is
    /// presented to, so an ended one is never read.
    fn note(&mut self, seen: Visibility) {
        let Some(live) = self.live.as_mut().filter(|live| live.visibility != seen) else {
            return;
        };
        live.visibility = seen;
        let host = live.id;
        if seen == Visibility::Hidden
            && let Some(gpu) = self.gpu.as_mut()
        {
            gpu.clear_live_hold();
        }
        if self.inbox.sighted(seen) {
            self.post(Report::Visibility { host });
        }
    }

    /// A hidden host that reads visible again, after the turn's controls so a barrier taken in
    /// the same wake cuts first: the owner is told, then the shown list, the cut a barrier made,
    /// is presented once before any frame, as the barrier would have. The tick held while it was
    /// hidden is due again from here.
    fn reveal(&mut self) {
        if self.cut_short
            || !self.hidden()
            || !self.live.as_ref().is_some_and(|live| visible(&live.window))
        {
            return;
        }
        self.note(Visibility::Visible);
        match self.redraw() {
            Some(Presented::Failed) => self.end(HostEnd::Device),
            Some(Presented::Shown | Presented::Hidden) | None => {}
        }
    }

    /// Gives back each geometry neither list draws from.
    fn release_unneeded(&mut self) {
        let Self {
            slots, gpu, show, ..
        } = self;
        for slot in slots {
            let unneeded =
                slot.take_if(|built| !show.geometries().any(|id| id == built.geometry()));
            if let (Some(built), Some(gpu)) = (unneeded, gpu.as_mut()) {
                // Only another device's geometry comes back, and every one here is this device's.
                drop(gpu.release_built(built));
                #[cfg(test)]
                RELEASED.set(RELEASED.get() + 1);
            }
        }
    }

    /// One frame for the host it can be drawn to: unlist, present the cut first when a batch
    /// rides, build, compose, present the candidate, adopt it, give back what no list names and
    /// answer. A failed present or upload leaves nothing `Presented` and ends the host after the
    /// answer. A present that finds the host hidden stops the frame there, its pictures
    /// `Dropped`, and ends nothing. A frame for any other host is dropped.
    fn frame(&mut self, submission: Submission, clock: &impl Fn() -> Instant) {
        if self.drawing() != Some(submission.host) {
            return self.drop_frame(submission, clock());
        }
        let Submission {
            host,
            id,
            buf,
            mut input,
        } = submission;
        let mut drawn = if self.show.unlist(&buf, clock()) && input.is_some() {
            self.redraw().unwrap_or(Presented::Failed)
        } else {
            Presented::Shown
        };
        let scale = self
            .live
            .as_ref()
            .map_or(1.0, |live| live.window.opened().scale);
        let mut failed = None;
        let mut taken = None;
        if let Some(batch) = input.as_mut() {
            let took = if drawn == Presented::Shown {
                self.build(batch, &buf, scale)
            } else {
                Took {
                    taken: 0,
                    failed: None,
                    lost: false,
                }
            };
            batch.wipe();
            if took.lost {
                drawn = Presented::Failed;
            }
            failed = took.failed;
            taken = Some(took.taken);
        }
        let mut outcomes = dropped(&buf);
        let mut hold_paint = None;
        if drawn == Presented::Shown {
            hold_paint = self.prepare_line(&buf, clock());
            let Self { show, slots, .. } = &mut *self;
            outcomes = show.compose(&buf, clock(), |geometry| {
                if slots
                    .iter()
                    .flatten()
                    .any(|built| built.geometry() == geometry)
                {
                    return Geometry::Built;
                }
                match failed {
                    Some((id, failure)) if id == geometry => Geometry::Failed(failure),
                    _ => Geometry::Absent,
                }
            });
            drawn = self.present(Show::candidate);
        }
        // The shell compares this with an app switch, so what follows the present stays out of it.
        let at = clock();
        match drawn {
            Presented::Shown => {
                if hold_paint == Some(Ok(HoldPaint::Opaque))
                    && let Some(gpu) = self.gpu.as_mut()
                {
                    gpu.confirm_opaque_hold();
                }
                self.show.adopt();
            }
            Presented::Hidden | Presented::Failed => {
                if buf.line().hold().is_some()
                    && let Some(gpu) = self.gpu.as_mut()
                {
                    gpu.clear_live_hold();
                }
                for outcome in outcomes.iter_mut().flatten() {
                    if *outcome == Outcome::Presented {
                        *outcome = Outcome::Dropped;
                    }
                }
            }
        }
        self.release_unneeded();
        let tick = self.due(clock());
        let report = Report::Frame {
            host,
            submission: id,
            at,
            outcomes,
            taken,
            tick,
        };
        let hold_paint = hold_paint.filter(|_| drawn == Presented::Shown);
        let event = Event::frame(&self.inbox, report, buf, input).with_hold(hold_paint);
        self.deliver(event);
        match drawn {
            Presented::Failed => self.end(HostEnd::Device),
            Presented::Shown | Presented::Hidden => {}
        }
    }

    /// Builds the hold's line `buf` carries into the device's slot once its revision moved, or
    /// clears the slot for none. The analytic mask streams without touching the picture mesh.
    fn prepare_line(&mut self, buf: &FrameBuf, now: Instant) -> Option<Result<HoldPaint, ()>> {
        let gpu = self.gpu.as_mut()?;
        let Some(hold) = buf.line().hold() else {
            gpu.clear_live_hold();
            self.build_line(buf);
            return None;
        };
        self.line = None;
        let surface = self.live.as_ref()?.surface.as_ref()?;
        gpu.write_live_hold(
            &mut self.mesh,
            hold,
            buf.line().revision(),
            now,
            surface.size(),
        )
    }

    fn build_line(&mut self, buf: &FrameBuf) {
        let line = buf.line();
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        if self.line == Some(line.revision()) || self.mesh.building() {
            return;
        }
        self.line = Some(line.revision());
        #[cfg(test)]
        step(Step::Line);
        // A line refused leaves the slot empty; a loss fails the present after it.
        let written = line.get().is_some_and(|(points, width)| {
            self.mesh.hold_line(points, width).is_ok() && gpu.write_line(&self.mesh).is_ok()
        });
        if !written {
            gpu.clear_line();
        }
    }

    /// Builds `batch`'s parts in order and stops at the first it can't take: one that doesn't
    /// continue what the mesh holds, one with no slot free, or one that fails, which cancels its
    /// build. A part of a geometry already built is taken and skipped. Labels raster at the
    /// scale `frame` draws the geometry at, up to [`MAX_LABEL_SCALE`], when the part is the
    /// whole geometry; a page that can't hold them there is drawn only at 1, so the page's
    /// admission at a label's own size is never lost to a larger raster.
    fn build(&mut self, batch: &BuildInput, frame: &FrameBuf, view_scale: f32) -> Took {
        let mut took = Took {
            taken: 0,
            failed: None,
            lost: false,
        };
        for current @ (id, part) in batch.parts() {
            if self
                .slots
                .iter()
                .flatten()
                .any(|built| built.geometry() == id)
            {
                took.taken += 1;
                continue;
            }
            let Some(free) = self.slots.iter().position(Option::is_none) else {
                break;
            };
            if part.from == Cursor::START {
                self.wipe_labels();
                self.mesh.begin(id);
                self.sheet.begin(id);
            }
            let scale = if part.from == Cursor::START && part.to.is_none() {
                label_scale(frame, id, batch, part, view_scale)
            } else {
                1.0
            };
            let extended = self
                .mesh
                .extend_part(batch, current)
                .and_then(|()| self.labels(batch, part, scale));
            let extended = extended.and_then(|()| match part.to {
                Some(_) => Ok(()),
                None => self.mesh.finish().map(|()| self.sheet.finish()),
            });
            if let Err(failure) = extended {
                if failure != Failure::Order {
                    self.cancel_build();
                    took.failed = Some((id, failure));
                }
                break;
            }
            if part.to.is_none() {
                #[cfg(test)]
                step(Step::Upload);
                let (placed, halo) = (self.sheet.placed(), self.sheet.halo());
                let uploaded = self.gpu.as_mut().map(|gpu| match &mut self.raster {
                    Labels::Ready(raster) if !placed.is_empty() => raster
                        .page(extent(placed)[1], |pixels, stride| {
                            ring(placed, halo, pixels, stride);
                            let page = Page {
                                placed,
                                pixels,
                                stride,
                                halo,
                            };
                            gpu.upload(&self.mesh, Some(page))
                        })
                        .ok_or(Failure::Label),
                    _ => Ok(gpu.upload(&self.mesh, None)),
                });
                self.wipe_labels();
                match uploaded {
                    Some(Ok(Ok(built))) => self.slots[free] = Some(built),
                    Some(Ok(Err(GpuFailure::Budget))) => {
                        took.failed = Some((id, Failure::Budget));
                        break;
                    }
                    Some(Err(failure)) => {
                        took.failed = Some((id, failure));
                        break;
                    }
                    _ => {
                        took.lost = true;
                        break;
                    }
                }
            }
            took.taken += 1;
        }
        took
    }

    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    pub(crate) fn set_page(&mut self, page: impl super::LabelPage<Layout = u16> + 'static) {
        assert!(
            matches!(self.raster, Labels::Unmade),
            "a fresh page must be needed"
        );
        self.raster = Labels::Ready(Box::new(Raster::Test(Box::new(page))));
    }

    /// Parts taken, build failure, and whether the build reached upload (no device).
    #[cfg(all(test, not(any(windows, target_os = "macos"))))]
    pub(crate) fn build_without_device(
        &mut self,
        batch: &BuildInput,
    ) -> (u32, Option<(GeometryId, Failure)>, bool) {
        let took = self.build(batch, &FrameBuf::new(), 1.0);
        (took.taken, took.failed, took.lost)
    }

    /// Answers a frame the stage doesn't draw: each listed picture `Dropped`, the batch wiped with
    /// none of it taken, and both buffers home on the one report that carries leases.
    fn drop_frame(&mut self, submission: Submission, at: Instant) {
        let Submission {
            host,
            id,
            buf,
            mut input,
        } = submission;
        let outcomes = dropped(&buf);
        let taken = input.as_mut().map(|batch| {
            batch.wipe();
            0
        });
        let tick = self.due(at);
        let report = Report::Frame {
            host,
            submission: id,
            at,
            outcomes,
            taken,
            tick,
        };
        let event = Event::frame(&self.inbox, report, buf, input);
        self.deliver(event);
    }

    /// Wants a tick at the compositor's next refresh, or a sixtieth of a second on when its clock
    /// can't be read.
    fn want(&mut self, now: Instant) {
        self.wanted = Some(match refresh(now) {
            Some((at, period)) => Tick {
                at,
                interval: Some(period),
            },
            None => Tick {
                at: now + Duration::from_micros(16_667),
                interval: None,
            },
        });
    }

    /// The wanted tick, taken if it is due at `at`. It is held while the host stands hidden,
    /// so nothing of it is drawn on a refresh.
    fn due(&mut self, at: Instant) -> Option<Tick> {
        let hidden = self.hidden();
        self.wanted.take_if(|tick| !hidden && tick.at <= at)
    }

    /// A due tick with no frame to ride on.
    fn tick(&mut self, at: Instant) {
        if let Some(tick) = self.due(at) {
            self.post(Report::Tick(tick));
        }
    }
}

/// Every picture `buf` lists answers `Dropped`.
fn dropped(buf: &FrameBuf) -> [Option<Outcome>; PICTURES] {
    let mut outcomes = [None; PICTURES];
    for outcome in outcomes.iter_mut().take(buf.pictures().len()) {
        *outcome = Some(Outcome::Dropped);
    }
    outcomes
}

#[cfg(test)]
impl Stage {
    /// The bytes the mesh reserves.
    pub(crate) fn mesh_reserved(&self) -> usize {
        self.mesh.reserved()
    }

    /// The bytes the backing cards' mesh reserves.
    pub(crate) fn plates_reserved(&self) -> usize {
        self.plates.reserved()
    }
}

#[cfg(all(test, windows))]
impl Stage {
    /// Puts in the device the stage opens hosts on, before its first open. A stage lent the
    /// software adapter's device opens that adapter again once this device is dropped.
    pub(crate) fn lend(&mut self, gpu: Gpu) {
        if gpu.on_cpu() {
            self.open = Gpu::software;
        }
        self.gpu = Some(gpu);
        self.used = true;
    }

    /// The label sheet, and the page once the raster is made.
    pub(crate) fn label_page(&mut self) -> (&Sheet, Option<Vec<u8>>) {
        let page = match &mut self.raster {
            Labels::Ready(raster) => raster.read(),
            _ => None,
        };
        (&self.sheet, page)
    }

    /// Makes every later lock of the made raster's page answer a refusal.
    pub(crate) fn refuse_lock(&mut self) {
        if let Labels::Ready(raster) = &mut self.raster {
            raster.refuse_lock();
        }
    }

    /// The device, while the stage keeps one.
    pub(crate) fn device(&mut self) -> Option<&mut Gpu> {
        self.gpu.as_mut()
    }

    /// The held host's window.
    pub(crate) fn window(&mut self) -> Option<&mut Window> {
        self.live.as_mut().map(|live| &mut live.window)
    }

    /// The device, the host's surface and the geometry slots, for a test to present directly.
    pub(crate) fn direct(&mut self) -> (&mut Gpu, &Surface, &[Option<Built>; UPLOADED]) {
        let live = self.live.as_ref().expect("a live host");
        (
            self.gpu.as_mut().expect("a device"),
            live.surface.as_ref().expect("a surface"),
            &self.slots,
        )
    }
}

/// What a present's answer comes to: an image refused while the window reads hidden is no loss.
fn answered(failure: Option<GpuFailure>, window: &Window) -> Presented {
    match failure {
        None => Presented::Shown,
        Some(GpuFailure::NoImage) if !visible(window) => Presented::Hidden,
        Some(_) => Presented::Failed,
    }
}

/// Whether the window can be seen, unless a test says it can't.
fn visible(window: &Window) -> bool {
    #[cfg(test)]
    if HIDDEN.get() {
        return false;
    }
    window.visible()
}

/// Shows the window, as a test reads the step back.
fn show(window: &Window) -> bool {
    #[cfg(test)]
    step(Step::Show);
    window.show()
}

/// Covers the window, as a test reads the step back.
fn exclude(window: &Window) -> Result<u32, Option<u32>> {
    #[cfg(test)]
    step(Step::Cover);
    #[cfg(test)]
    hook(Step::Cover, window);
    window.exclude()
}

/// Attaches and commits, places, covers under the lease when one is given, shows and reads the
/// place back, in that order: the first step that can't be confirmed fails the open, so a host is
/// never shown before it is covered.
fn ready(window: &Window, open: Open) -> Result<Option<Cover>, HostFailure> {
    if !window.visual().attach() {
        return Err(HostFailure::Window);
    }
    if window.place(open.behind) == Stack::Wrong {
        return Err(HostFailure::Stack);
    }
    let cover = match open.lease {
        Some(lease) => Some(Cover {
            lease,
            prior: exclude(window).map_err(|_| HostFailure::Exclusion)?,
        }),
        None => None,
    };
    if !show(window) {
        return Err(HostFailure::Window);
    }
    #[cfg(test)]
    hook(Step::Show, window);
    // A show may move a window in the order, so the place is read again after it.
    if window.stack(open.behind) == Stack::Wrong {
        return Err(HostFailure::Stack);
    }
    Ok(cover)
}

/// Hides the window, as a test reads the step back.
fn hide(window: &Window) -> bool {
    #[cfg(test)]
    step(Step::Hide);
    #[cfg(test)]
    hook(Step::Hide, window);
    window.hide()
}

/// Makes the test's change if it was set for this step.
#[cfg(test)]
fn hook(at: Step, window: &Window) {
    if let Some((on, change)) = HOOK.get()
        && on == at
    {
        HOOK.set(None);
        change(window);
    }
}

/// The scale a geometry's labels raster at: the largest scale `frame` draws its text at,
/// floored by a screen scene's stable placement (an entrance can scale a first frame down to a
/// tenth) and times the window's own, kept to [`MAX_LABEL_SCALE`]; 1 when the frame lists no
/// picture of it. Only records of objects with text count: a shape at another pose doesn't make
/// the labels beside it bigger.
fn label_scale(
    frame: &FrameBuf,
    geometry: GeometryId,
    batch: &BuildInput,
    part: Part<'_>,
    view_scale: f32,
) -> f32 {
    let Some(picture) = frame
        .pictures()
        .iter()
        .find(|picture| picture.geometry == geometry)
    else {
        return 1.0;
    };
    let texted = |record: &&Record| {
        usize::try_from(record.object)
            .ok()
            .and_then(|object| part.objects.get(object))
            .and_then(|object| batch.shapes(object))
            .is_some_and(|shapes| {
                shapes
                    .iter()
                    .any(|shape| matches!(shape, Shape::Text { .. }))
            })
    };
    most_scale(
        frame
            .records(picture)
            .iter()
            .filter(texted)
            .map(|record| record.transform),
        picture.screen,
        view_scale,
    )
}

/// The largest scale `transforms` draw at or `stable` places them at, times `view_scale`: a
/// pose's area square root, as the label shader takes it from the clip pose and the target's
/// size (where the target's size cancels), kept to [`MAX_LABEL_SCALE`]. 1 for nothing to draw,
/// or a scale that isn't finite.
fn most_scale(
    transforms: impl Iterator<Item = [f32; 6]>,
    stable: Option<f32>,
    view_scale: f32,
) -> f32 {
    let most = transforms
        .map(|[a, b, c, d, ..]| (a * d - b * c).abs().sqrt())
        .fold(0.0_f32, f32::max);
    let most = stable.map_or(most, |stable| most.max(stable));
    let scale = most * view_scale;
    if scale.is_finite() {
        scale.clamp(1.0, MAX_LABEL_SCALE)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pose scaling by `scale`, moved off the origin.
    fn posed(scale: f32) -> [f32; 6] {
        [scale, 0.0, 0.0, scale, 12.0, 4.0]
    }

    #[test]
    fn a_label_raster_scale_is_the_pose_s_area_times_the_window_s_kept_to_the_most() {
        assert_eq!(
            most_scale([].into_iter(), None, 2.0),
            1.0,
            "nothing to draw"
        );
        assert_eq!(most_scale([posed(1.0)].into_iter(), None, 1.0), 1.0);
        assert_eq!(most_scale([posed(2.0)].into_iter(), None, 1.0), 2.0);
        assert_eq!(most_scale([posed(2.0)].into_iter(), None, 1.25), 2.5);
        assert_eq!(
            most_scale([[0.0, 2.0, -2.0, 0.0, 0.0, 0.0]].into_iter(), None, 1.0),
            2.0,
            "a turn scales by its area"
        );
        assert_eq!(
            most_scale([posed(1.0), posed(3.0)].into_iter(), None, 2.0),
            4.0,
            "kept to 4"
        );
        assert_eq!(
            most_scale([posed(f32::NAN)].into_iter(), None, 1.0),
            1.0,
            "a pose that isn't a scale draws at 1"
        );
    }

    #[test]
    fn a_screen_label_raster_scale_is_its_placement_even_before_its_entrance_settles() {
        // 1440p at 120 DPI: a 1280x720 picture placed 1.6 logical pixels a canvas unit, the
        // window at 1.25, so 2 texels a unit. Grow enters at 0.1, Pop at 0.82.
        let placed = Some(1.6);
        assert_eq!(most_scale([].into_iter(), placed, 1.25), 2.0, "delayed");
        assert_eq!(
            most_scale([[0.16, 0.0, 0.0, 0.16, 9.0, 4.0]].into_iter(), placed, 1.25),
            2.0,
            "the first frame of a grow"
        );
        assert_eq!(
            most_scale(
                [[1.312, 0.0, 0.0, 1.312, 0.0, 0.0]].into_iter(),
                placed,
                1.25
            ),
            2.0,
            "the first frame of a pop"
        );
        assert_eq!(
            most_scale([[1.6, 0.0, 0.0, 1.6, 0.0, 0.0]].into_iter(), placed, 1.25),
            2.0,
            "and at rest"
        );
        assert_eq!(
            most_scale([posed(2.0)].into_iter(), placed, 1.25),
            2.5,
            "a pose past its placement still counts"
        );
    }
}

/// The guard, for every way the thread ends: it retires the host as a retire does, then posts
/// `Stopped` through the stage's own inbox unless the route is what failed. An unwind destroys
/// the window only, since a panic may have left the device in doubt.
impl Drop for Stage {
    fn drop(&mut self) {
        let (host, gone) = match self.live.take() {
            None => (None, true),
            Some(mut live) => {
                if !thread::panicking() && self.retiring.is_none() {
                    self.prepare_teardown(&mut live);
                    #[cfg(test)]
                    step(Step::Destroy);
                }
                (Some(live.id), live.window.destroy())
            }
        };
        self.post(Report::Stopped { host, gone });
    }
}

/// What every stage in a test process did, for the measurement to read.
#[cfg(test)]
pub(crate) mod count {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Turns that reached the frame take.
    pub(crate) static TURNS: AtomicU64 = AtomicU64::new(0);
    /// The most submissions a turn found unretired.
    pub(crate) static MOST: AtomicU64 = AtomicU64::new(0);
    /// Turns that found the device at the in-flight limit.
    pub(crate) static FULL: AtomicU64 = AtomicU64::new(0);

    pub(super) fn turned(in_flight: u64, full: u64) {
        TURNS.fetch_add(1, Ordering::Relaxed);
        MOST.fetch_max(in_flight, Ordering::Relaxed);
        FULL.fetch_add(full, Ordering::Relaxed);
    }
}
