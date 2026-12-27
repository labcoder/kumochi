//! The Mac's permissions: Microphone, Input Monitoring, Screen Recording and Other apps, read
//! and asked for on one worker thread, so a hung system call holds that thread and never
//! multiplies them. The fixed links are opened here; Chat's link allowlist isn't widened. How it
//! fits: docs/development/permissions.md.

use std::cell::RefCell;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use kumochi_shell_core::grants::follow::{Follow, Look, Told, Window};
use kumochi_shell_core::grants::{
    Access, AttemptId, ControlPane, Grant, Guide, How, Offer, ReadId, Refused, Route, Seen,
};
use kumochi_shell_core::platform::macos::control::{self, ControlAccess};
use kumochi_shell_core::platform::macos::keys::{self, ListenAccess};
use kumochi_shell_core::platform::macos::permission;
use kumochi_shell_core::platform::macos::privacy::{self, Pane};
use kumochi_shell_core::platform::macos::screen_access;
use kumochi_shell_core::platform::macos::settings_window::{self, Notice};
use nsh_core::element::run_on_main_thread;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::rc::autoreleasepool;

use super::{Mac, grant_tile};
use crate::platform::{GrantReport, Grants, note_failure};

mod microphone;

type Job = Box<dyn FnOnce() + Send>;

/// The one worker, started on first use; none when the system refused the thread.
static WORKER: OnceLock<Option<Worker>> = OnceLock::new();

struct Worker {
    sender: mpsc::Sender<Job>,
    thread: std::thread::JoinHandle<()>,
}

/// The attempt this backend serves.
static ATTEMPTS: Attempts = Attempts::new();

/// The newest pending read per grant.
static READS: Reads = Reads::new();

/// The one follow, from the engine's ask until its attempt is retired. Every hop checks its
/// attempt here, from any thread: the main thread's start, a wake, the helper's word, a due read,
/// the retirement. A retired or replaced attempt is gone for good, so its start, queued on the
/// main thread before, does nothing.
static FOLLOWING: Mutex<Option<Following>> = Mutex::new(None);

struct Following {
    id: AttemptId,
    /// The sender its thread receives on, once the main thread started it.
    wakes: Option<mpsc::Sender<Wake>>,
    /// Whether its helper shows now: a periodic read queued on the worker runs only while it does.
    shown: bool,
}

fn following() -> MutexGuard<'static, Option<Following>> {
    FOLLOWING.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// The main thread's workspace notices for the follow of attempt `id`, let go when the attempt
    /// is retired: observers live and drop on the thread they were made on.
    static WATCHING: RefCell<Option<(AttemptId, settings_window::Watch)>> =
        const { RefCell::new(None) };
}

/// What wakes a follow before its own clock. The follow reads the front app itself as it takes
/// each, so a word that arrives late never stands for the front as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// The front app may have changed, and the screen under it too when `fresh`: a Space change
    /// or a wake.
    Front { fresh: bool },
    /// The Mac sleeps: not in front, whatever app the workspace still names.
    Asleep,
    /// The link opened again for Show System Settings.
    Show,
    /// System Settings quit: the process that did.
    Quit(i32),
    /// Whether the helper shows where it was last told.
    Visible(bool),
    /// Reduce Motion on or off.
    Motion(bool),
}

impl Grants for Mac {
    const GATED: &'static [Grant] = &[
        Grant::Microphone,
        Grant::Keys,
        Grant::Screen,
        Grant::Control,
    ];

    fn control_pane() -> ControlPane {
        control::pane()
    }

    fn read(tell: impl Fn(GrantReport) + Clone + Send + 'static, grant: Grant, id: ReadId) {
        queue_read(tell, grant, id, move || {
            GrantReport::Read(grant, id, read_now(grant))
        });
    }

    fn ask(
        tell: impl Fn(GrantReport) + Clone + Send + Sync + 'static,
        id: AttemptId,
        grant: Grant,
        how: How,
    ) {
        ATTEMPTS.serve(id, grant);
        let report = tell.clone();
        let job: Job = Box::new(move || {
            let open = move || privacy::open_pane(pane(grant));
            let asked = match grant {
                Grant::Keys => carry_out(
                    &ATTEMPTS,
                    id,
                    || {
                        // Input Monitoring's alert has listed the app, so without a tile its switch is there.
                        let tile = grant_tile::prepare();
                        let guide = if tile { Guide::Tile } else { Guide::Switch };
                        (guide, keys::listen_access())
                    },
                    |(guide, listen), _| keys_route(how, listen, guide, keys::request_listen, open),
                ),
                Grant::Control => carry_out(
                    &ATTEMPTS,
                    id,
                    || control_guide(control::pane(), grant_tile::prepare),
                    |guide, live| control_route(how, guide, control::request, live, open),
                ),
                Grant::Screen => screen_press(
                    &ATTEMPTS,
                    id,
                    how,
                    grant_tile::prepare,
                    screen_access::request,
                    open,
                ),
                Grant::Microphone => microphone::press(
                    &ATTEMPTS,
                    id,
                    || microphone::prepare(how, permission::read(), microphone::prepared),
                    report.clone(),
                    permission::prompt,
                    open,
                ),
            };
            if let Some(asked) = asked {
                report(GrantReport::Asked(id, asked));
            }
        });
        let queued = worker().is_some_and(|sender| sender.send(job).is_ok());
        if !queued {
            tell(GrantReport::Asked(id, Err(Refused::Unopened)));
        }
    }

    fn follow(tell: impl Fn(GrantReport) + Clone + Send + 'static, id: AttemptId) {
        follow_from_main(tell, id, System);
    }

    fn poll(
        tell: impl Fn(GrantReport) + Clone + Send + 'static,
        id: AttemptId,
        grant: Grant,
        read: ReadId,
    ) {
        queue_read(tell, grant, read, move || polled(id, grant, read, read_now));
    }

    fn helper_shown(id: AttemptId, shows: bool) {
        if let Some(following) = following().as_mut().filter(|following| following.id == id) {
            following.shown = shows;
            if let Some(wakes) = &following.wakes {
                wakes.send(Wake::Visible(shows)).ok();
            }
        }
    }

    fn show(id: AttemptId) {
        let Some(pane) = ATTEMPTS.want_reopen(id).map(pane) else {
            return;
        };
        if let Some(worker) = WORKER.get().and_then(Option::as_ref) {
            worker
                .sender
                .send(Box::new(move || {
                    shown_again(&ATTEMPTS, id, || privacy::open_pane(pane));
                }))
                .ok();
        }
    }

    fn retire(id: AttemptId) {
        ATTEMPTS.retire(id);
        {
            let mut following = following();
            if following
                .as_ref()
                .is_some_and(|following| following.id == id)
            {
                *following = None;
            }
        }
        drop(run_on_main_thread(move || {
            WATCHING.with_borrow_mut(|watching| {
                if watching.as_ref().is_some_and(|(watched, _)| *watched == id) {
                    *watching = None;
                }
            });
        }));
    }
}

/// The attempt whose helper shows now, if any.
fn shown() -> Option<AttemptId> {
    following()
        .as_ref()
        .filter(|following| following.shown)
        .map(|following| following.id)
}

/// What a due read for attempt `id` tells: the grant read with `now`, only while `id`'s helper
/// still shows as the read starts.
fn polled(
    id: AttemptId,
    grant: Grant,
    read: ReadId,
    now: impl FnOnce(Grant) -> Option<Seen>,
) -> GrantReport {
    if shown() == Some(id) {
        GrantReport::Read(grant, read, now(grant))
    } else {
        GrantReport::Unread(grant, read)
    }
}

/// Show System Settings' job on the worker: reopens the link, and once it opened wakes the
/// follow from here.
fn shown_again(attempts: &Attempts, id: AttemptId, open: impl FnOnce() -> bool) {
    if reopen(attempts, id, open) {
        wake(id, Wake::Show);
    }
}

/// Wakes attempt `id`'s follow, if it still follows. From any thread.
fn wake(id: AttemptId, wake: Wake) {
    let following = following();
    if let Some(wakes) = following
        .as_ref()
        .filter(|following| following.id == id)
        .and_then(|following| following.wakes.as_ref())
    {
        wakes.send(wake).ok();
    }
}

/// Follows attempt `id` from now, in place of any follow before it, whose thread then ends; the
/// follow starts on the main thread, where the workspace's observers live, when it runs the start.
fn follow_from_main(
    tell: impl Fn(GrantReport) + Send + 'static,
    id: AttemptId,
    sample: impl Sample + Send + 'static,
) {
    *following() = Some(Following {
        id,
        wakes: None,
        shown: false,
    });
    drop(run_on_main_thread(move || {
        start_following(tell, id, sample);
    }));
}

/// Starts following for `id`, if it's still the follow wanted; nothing once it was retired or
/// replaced, or when the system refused the thread, and the row still has every control.
fn start_following(
    tell: impl Fn(GrantReport) + Send + 'static,
    id: AttemptId,
    sample: impl Sample + Send + 'static,
) {
    let (sender, wakes) = mpsc::channel();
    match following().as_mut() {
        Some(wanted) if wanted.id == id && wanted.wakes.is_none() => wanted.wakes = Some(sender),
        _ => return,
    }
    // Subscribed before the first reads, on the same thread, so no notice falls between them. A
    // headless engine has no main thread of its own, and nothing to watch.
    let watch = MainThreadMarker::new().map(|mtm| {
        settings_window::watch(
            move |notice| {
                let woke = match notice {
                    Notice::Front { fresh } => Wake::Front { fresh },
                    Notice::Asleep => Wake::Asleep,
                    Notice::Quit(pid) => Wake::Quit(pid),
                    Notice::Motion => Wake::Motion(settings_window::reduce_motion()),
                };
                wake(id, woke);
            },
            mtm,
        )
    });
    let follower = Follower::new(
        id,
        Instant::now(),
        sample.front(),
        settings_window::reduce_motion(),
    );
    let started = std::thread::Builder::new()
        .name("grants-follow".into())
        .spawn(move || follow_window(follower, &wakes, &tell, &sample));
    if started.is_err() {
        tracing::warn!("the permissions follow didn't start");
        return;
    }
    WATCHING.set(watch.map(|watch| (id, watch)));
}

/// Follows System Settings' window for attempt `id` until the window is gone or the follow is let
/// go, which closes `wakes`. Sleeps until the follow's next look or a wake.
fn follow_window(
    mut follower: Follower,
    wakes: &mpsc::Receiver<Wake>,
    tell: &impl Fn(GrantReport),
    sample: &impl Sample,
) {
    let id = follower.id;
    loop {
        let woke = match follower.follow.next() {
            Some((at, _)) => match wakes.recv_timeout(at.saturating_duration_since(Instant::now()))
            {
                Ok(wake) => Some(wake),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match wakes.recv() {
                Ok(wake) => Some(wake),
                Err(_) => return,
            },
        };
        let reports = autoreleasepool(|_| follower.turn(Instant::now(), woke, sample));
        for report in reports {
            let gone = report == GrantReport::Gone(id);
            tell(report);
            if gone {
                return;
            }
        }
    }
}

/// What a follow reads of System Settings: the system's, or a test's.
trait Sample {
    /// Whether System Settings is the front app now.
    fn front(&self) -> bool;
    /// System Settings' process, while it runs.
    fn owner(&self) -> Option<i32>;
    fn windows(&self, owner: i32) -> Option<Vec<Window>>;
    fn window(&self, owner: i32, id: u32) -> Option<Window>;
}

struct System;

impl Sample for System {
    fn front(&self) -> bool {
        settings_window::in_front()
    }

    fn owner(&self) -> Option<i32> {
        settings_window::owner()
    }

    fn windows(&self, owner: i32) -> Option<Vec<Window>> {
        settings_window::windows(owner)
    }

    fn window(&self, owner: i32, id: u32) -> Option<Window> {
        settings_window::window(owner, id)
    }
}

/// One attempt's follow, and the process it follows once found, so a later System Settings is
/// never taken for it.
struct Follower {
    id: AttemptId,
    follow: Follow,
    owner: Option<i32>,
}

impl Follower {
    /// Starts with what the main thread saw: a link that opened needn't have brought System
    /// Settings forward yet, and looks wait until it's in front.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "what the main thread saw: two yes or no answers"
    )]
    fn new(id: AttemptId, now: Instant, front: bool, reduced: bool) -> Self {
        let mut follow = Follow::new(now);
        follow.reduce_motion(reduced);
        if !front {
            follow.behind(now);
        }
        Self {
            id,
            follow,
            owner: None,
        }
    }

    /// One wake, or the follow's own clock when there's none: what the pump is told.
    fn turn(&mut self, now: Instant, woke: Option<Wake>, sample: &impl Sample) -> Vec<GrantReport> {
        let told = match woke {
            Some(Wake::Front { fresh }) => self.follow.seen(now, sample.front(), fresh),
            Some(Wake::Asleep) => self.follow.seen(now, false, true),
            Some(Wake::Show) => self.follow.show(now, sample.front()),
            Some(Wake::Quit(pid)) if self.owner.is_none_or(|owner| owner == pid) => {
                self.follow.ended()
            }
            Some(Wake::Quit(_)) => None,
            Some(Wake::Visible(shows)) => {
                self.follow.visible(now, shows);
                None
            }
            Some(Wake::Motion(on)) => {
                self.follow.reduce_motion(on);
                None
            }
            None => match self.follow.next() {
                Some((at, Look::Scan)) if at <= now => {
                    if self.owner.is_none() {
                        self.owner = sample.owner();
                    }
                    let windows = self.owner.and_then(|owner| sample.windows(owner));
                    self.follow.scanned(now, windows.as_deref())
                }
                Some((at, Look::Window(id))) if at <= now => {
                    let window = self.owner.and_then(|owner| sample.window(owner, id));
                    self.follow.looked(now, window)
                }
                _ => None,
            },
        };
        let mut reports: Vec<_> = told
            .map(|told| match told {
                Told::Anchor(anchor) => GrantReport::Anchor(self.id, anchor),
                Told::Gone => GrantReport::Gone(self.id),
            })
            .into_iter()
            .collect();
        if self.follow.due(now) {
            reports.push(GrantReport::Due(self.id));
        }
        reports
    }
}

/// The attempt the backend serves until it's retired, and whether a reopen of its link waits on
/// the worker. Each system call claims the attempt just before it's made, after any read it
/// needed, so an attempt retired by then never reaches the system.
struct Attempts(Mutex<Option<Served>>);

#[derive(Clone, Copy)]
struct Served {
    id: AttemptId,
    grant: Grant,
    reopen: bool,
}

impl Attempts {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn served(&self) -> MutexGuard<'_, Option<Served>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Serves `id` from now, in place of any attempt before it.
    fn serve(&self, id: AttemptId, grant: Grant) {
        *self.served() = Some(Served {
            id,
            grant,
            reopen: false,
        });
    }

    /// Stops serving `id`; another attempt stays served.
    fn retire(&self, id: AttemptId) {
        let mut served = self.served();
        if served.is_some_and(|served| served.id == id) {
            *served = None;
        }
    }

    /// Whether `id` is still served, checked just before a system call. The lock isn't held
    /// across the call, which may hang.
    fn claim(&self, id: AttemptId) -> bool {
        self.served().is_some_and(|served| served.id == id)
    }

    /// Marks one reopen of `id`'s link pending, with its grant; none when `id` isn't served or a
    /// reopen already waits, so presses behind a busy worker queue one.
    fn want_reopen(&self, id: AttemptId) -> Option<Grant> {
        let mut served = self.served();
        let pending = served
            .as_mut()
            .filter(|served| served.id == id && !served.reopen)?;
        pending.reopen = true;
        Some(pending.grant)
    }

    /// Takes `id`'s pending reopen, if it's still served.
    fn take_reopen(&self, id: AttemptId) -> bool {
        self.served()
            .as_mut()
            .filter(|served| served.id == id)
            .is_some_and(|served| std::mem::take(&mut served.reopen))
    }
}

/// One pending read per grant, even while the worker is stuck. A new read replaces the one
/// waiting in its slot, but an in-flight system call can finish. A queued wake owns that slot
/// until it runs or the receiver drops it.
struct Reads {
    microphone: ReadSlot,
    keys: ReadSlot,
    screen: ReadSlot,
    control: ReadSlot,
}

type ReadSlot = Mutex<Option<PendingRead>>;

struct PendingRead {
    run: Job,
    failed: Job,
}

struct ReadWake(Option<&'static ReadSlot>);

impl ReadWake {
    fn take(&mut self) -> Option<PendingRead> {
        self.0
            .take()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn run(mut self) {
        if let Some(read) = self.take() {
            (read.run)();
        }
    }
}

impl Drop for ReadWake {
    fn drop(&mut self) {
        if let Some(read) = self.take() {
            (read.failed)();
        }
    }
}

impl Reads {
    const fn new() -> Self {
        Self {
            microphone: Mutex::new(None),
            keys: Mutex::new(None),
            screen: Mutex::new(None),
            control: Mutex::new(None),
        }
    }

    fn queue(&'static self, grant: Grant, read: PendingRead, send: &mpsc::Sender<Job>) {
        let slot = match grant {
            Grant::Microphone => &self.microphone,
            Grant::Keys => &self.keys,
            Grant::Screen => &self.screen,
            Grant::Control => &self.control,
        };
        let mut pending = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.replace(read).is_some() {
            return;
        }
        let wake = ReadWake(Some(slot));
        let result = send.send(Box::new(move || wake.run()));
        drop(pending);
        drop(result);
    }
}

fn queue_read(
    tell: impl Fn(GrantReport) + Clone + Send + 'static,
    grant: Grant,
    id: ReadId,
    read: impl FnOnce() -> GrantReport + Send + 'static,
) {
    queue_read_on(&READS, worker(), tell, grant, id, read);
}

fn queue_read_on(
    reads: &'static Reads,
    sender: Option<&mpsc::Sender<Job>>,
    tell: impl Fn(GrantReport) + Clone + Send + 'static,
    grant: Grant,
    id: ReadId,
    read: impl FnOnce() -> GrantReport + Send + 'static,
) {
    if let Some(sender) = sender {
        let reply = tell.clone();
        reads.queue(
            grant,
            PendingRead {
                run: Box::new(move || reply(read())),
                failed: Box::new(move || tell(GrantReport::Read(grant, id, None))),
            },
            sender,
        );
    } else {
        tell(GrantReport::Read(grant, id, None));
    }
}

fn worker() -> Option<&'static mpsc::Sender<Job>> {
    worker_in(
        &WORKER,
        || {
            let (sender, receive) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("grants".into())
                .spawn(move || {
                    for job in receive {
                        autoreleasepool(|_| job());
                    }
                })
                .map(|thread| Worker { sender, thread })
        },
        || tracing::warn!("the permissions worker didn't start"),
    )
}

fn worker_in(
    slot: &OnceLock<Option<Worker>>,
    start: impl FnOnce() -> std::io::Result<Worker>,
    log: impl FnOnce() + Send + 'static,
) -> Option<&mpsc::Sender<Job>> {
    slot.get_or_init(|| start().inspect_err(|_| note_failure(log)).ok())
        .as_ref()
        .filter(|worker| !worker.thread.is_finished())
        .map(|worker| &worker.sender)
}

/// `grant` as the system reads it now; none for a grant this backend doesn't gate, or when the
/// system's answer doesn't say.
fn read_now(grant: Grant) -> Option<Seen> {
    match grant {
        Grant::Keys => Some(seen(keys::listen_access())),
        Grant::Control => control_seen(control::access()),
        Grant::Screen => Some(screen_seen(screen_access::access())),
        Grant::Microphone => permission::read().map(microphone::seen),
    }
}

/// The list System Settings keeps `grant` in, which a press opens and Show System Settings opens
/// again.
fn pane(grant: Grant) -> Pane {
    match grant {
        Grant::Keys => Pane::InputMonitoring,
        Grant::Control => Pane::Control,
        Grant::Screen => Pane::ScreenRecording,
        Grant::Microphone => Pane::Microphone,
    }
}

/// What the row reads for Screen Recording. No read says whether macOS can still show its alert,
/// so every read offers it and the machine's budget keeps it to one a launch.
fn screen_seen(access: Access) -> Seen {
    Seen {
        access,
        offer: Offer::Prompt,
    }
}

/// What the row reads for the permission to use other apps. Trusted without an answer about
/// every app is allowed only where macOS has no such question; from 27.3 it could be one chosen
/// app, so there it is no answer at all. macOS shows its own alert only before 27.3.
fn control_seen(read: ControlAccess) -> Option<Seen> {
    let scoped = read.pane == ControlPane::Override;
    let access = match (read.trusted, read.all) {
        (false, _) => Access::Off,
        (true, Some(false)) => Access::Limited,
        (true, None) if scoped => return None,
        (true, Some(true) | None) => Access::On,
    };
    let offer = if scoped {
        Offer::Settings
    } else {
        Offer::Prompt
    };
    Some(Seen { access, offer })
}

fn seen(listen: ListenAccess) -> Seen {
    Seen {
        access: if listen.granted {
            Access::On
        } else {
            Access::Off
        },
        offer: if listen.unanswered {
            Offer::Prompt
        } else {
            Offer::Settings
        },
    }
}

/// Carries out one press for the attempt: `ready` prepares the tile and reads the grant afresh,
/// then the attempt is claimed just before the system call. None when the attempt was retired
/// first: nothing is asked or told. A route that makes a second call claims again through its
/// `live`, and no claim holds the lock over a call.
fn carry_out<Ready, Output>(
    attempts: &Attempts,
    id: AttemptId,
    ready: impl FnOnce() -> Ready,
    route: impl FnOnce(Ready, &dyn Fn() -> bool) -> Output,
) -> Option<Output> {
    if !attempts.claim(id) {
        return None;
    }
    let ready = ready();
    attempts
        .claim(id)
        .then(|| route(ready, &|| attempts.claim(id)))
}

/// Opens the attempt's link again, once for every Show pressed since the last reopen; whether it
/// opened.
fn reopen(attempts: &Attempts, id: AttemptId, open: impl FnOnce() -> bool) -> bool {
    if !attempts.take_reopen(id) {
        return false;
    }
    let opened = open();
    if !opened {
        tracing::warn!("a permission's settings didn't open again");
    }
    opened
}

/// Opens the list first with a tile. Ask macOS instead, or the main button without a tile, uses
/// the alert while macOS can still show it.
fn keys_route(
    how: How,
    listen: ListenAccess,
    guide: Guide,
    request: impl FnOnce(),
    open: impl FnOnce() -> bool,
) -> Result<Route, Refused> {
    if listen.unanswered && (how == How::Request || (how == How::Main && guide != Guide::Tile)) {
        request();
        return Ok(Route::Handed);
    }
    match how {
        How::Request => Err(Refused::Spent),
        How::Main | How::Settings => {
            if open() {
                Ok(Route::Settings(guide))
            } else {
                Err(Refused::Unopened)
            }
        }
    }
}

/// What the helper says beside the other apps' pane. From macOS 27.3 the person adds the app with
/// the pane's own button, so no tile is prepared; before, the pane may not list the app yet.
fn control_guide(pane: ControlPane, tile: impl FnOnce() -> bool) -> Guide {
    if pane == ControlPane::Override {
        Guide::Choose
    } else if tile() {
        Guide::Tile
    } else {
        Guide::List
    }
}

/// A press on Screen Recording's row, carried out for attempt `id` as Input Monitoring's is: the
/// list first when `tile` prepared one to drag, else macOS's alert, which the machine offers once
/// a launch.
fn screen_press(
    attempts: &Attempts,
    id: AttemptId,
    how: How,
    tile: impl FnOnce() -> bool,
    request: impl FnOnce(),
    open: impl FnOnce() -> bool,
) -> Option<Result<Route, Refused>> {
    carry_out(
        attempts,
        id,
        || if tile() { Guide::Tile } else { Guide::List },
        |guide, live| control_route(how, guide, request, live, open),
    )
}

/// A press on the other apps' row, or on Screen Recording's, which never has `Guide::Choose`.
/// Before macOS 27.3 it works as Input Monitoring's does: the list first with a tile, else
/// macOS's alert, which the machine offers once a launch. From 27.3
/// (`Guide::Choose`) macOS shows no alert and has the person pick the app from those that asked,
/// so every press sends the request, and opens the pane while the attempt is still `live`. A
/// request that went out was asked, whether or not the pane then opened.
fn control_route(
    how: How,
    guide: Guide,
    request: impl FnOnce(),
    live: impl FnOnce() -> bool,
    open: impl FnOnce() -> bool,
) -> Result<Route, Refused> {
    let scoped = guide == Guide::Choose;
    if !scoped && (how == How::Request || (how == How::Main && guide != Guide::Tile)) {
        request();
        return Ok(Route::Handed);
    }
    if how == How::Request {
        return Err(Refused::Spent);
    }
    if scoped {
        request();
    }
    match ((!scoped || live()) && open(), scoped) {
        (true, _) => Ok(Route::Settings(guide)),
        (false, true) => Ok(Route::Handed),
        (false, false) => Err(Refused::Unopened),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use kumochi_shell_core::grants::place::Area;
    use nsh_core::element::{Component, IntoElement, NoEvent, Root, Scope, view};
    use nsh_core::main_thread::MainThreadTask;
    use nsh_core::{ApproxTextEngine, Core, Points, Size};

    use super::*;

    const UNANSWERED: ListenAccess = ListenAccess {
        granted: false,
        unanswered: true,
    };
    const ANSWERED: ListenAccess = ListenAccess {
        granted: false,
        unanswered: false,
    };
    const GRANTED: ListenAccess = ListenAccess {
        granted: true,
        unanswered: false,
    };

    /// The route, and which of the system's calls the press made: the alert, the link.
    fn route(
        how: How,
        listen: ListenAccess,
        guide: Guide,
        opens: fn() -> bool,
    ) -> (Result<Route, Refused>, bool, bool) {
        let (requested, opened) = (Cell::new(false), Cell::new(false));
        let route = keys_route(
            how,
            listen,
            guide,
            || requested.set(true),
            || {
                opened.set(true);
                opens()
            },
        );
        (route, requested.get(), opened.get())
    }

    /// Mutations: show the alert once it was answered, open the list while it can still show, or
    /// let Show System Settings show the alert.
    #[test]
    fn only_an_unanswered_grant_shows_the_alert_and_any_other_opens_the_list() {
        let list = (Ok(Route::Settings(Guide::List)), false, true);
        assert_eq!(
            route(How::Main, UNANSWERED, Guide::List, || true),
            (Ok(Route::Handed), true, false)
        );
        assert_eq!(route(How::Main, ANSWERED, Guide::List, || true), list);
        assert_eq!(route(How::Settings, UNANSWERED, Guide::List, || true), list);
    }

    #[test]
    fn the_main_button_opens_settings_first_when_a_tile_is_available() {
        assert_eq!(
            route(How::Main, UNANSWERED, Guide::Tile, || true),
            (Ok(Route::Settings(Guide::Tile)), false, true)
        );
        assert_eq!(
            route(How::Settings, ANSWERED, Guide::Switch, || true),
            (Ok(Route::Settings(Guide::Switch)), false, true)
        );
    }

    /// Mutation: open the list for Ask macOS instead once macOS won't ask.
    #[test]
    fn ask_macos_instead_shows_the_alert_or_refuses_as_spent() {
        assert_eq!(
            route(How::Request, UNANSWERED, Guide::Tile, || true),
            (Ok(Route::Handed), true, false)
        );
        assert_eq!(
            route(How::Request, ANSWERED, Guide::Tile, || true),
            (Err(Refused::Spent), false, false)
        );
    }

    /// Mutation: report a link that didn't open as System Settings.
    #[test]
    fn a_link_that_did_not_open_is_refused() {
        assert_eq!(
            route(How::Settings, ANSWERED, Guide::Tile, || false),
            (Err(Refused::Unopened), false, true)
        );
    }

    /// Mutations: read granted as off, or the alert's hint as the access.
    #[test]
    fn a_read_says_access_and_whether_the_alert_can_still_show() {
        let cases = [
            (UNANSWERED, Access::Off, Offer::Prompt),
            (ANSWERED, Access::Off, Offer::Settings),
            (GRANTED, Access::On, Offer::Settings),
        ];
        for (read, access, offer) in cases {
            assert_eq!(seen(read), Seen { access, offer }, "{read:?}");
        }
    }
    /// Which of the system's calls a press on the other apps' row made, in order.
    fn control(
        how: How,
        guide: Guide,
        opens: fn() -> bool,
    ) -> (Result<Route, Refused>, Vec<&'static str>) {
        let calls = RefCell::new(Vec::new());
        let route = control_route(
            how,
            guide,
            || calls.borrow_mut().push("request"),
            || true,
            || {
                calls.borrow_mut().push("open");
                opens()
            },
        );
        (route, calls.into_inner())
    }

    /// Before macOS 27.3 the press works as Input Monitoring's does. From 27.3 macOS shows no
    /// alert and lists only an app that asked, so the request goes first and the pane opens with
    /// the steps for choosing, without a tile. Mutations: show the alert on 27.3; open its pane
    /// without the request; prepare a tile there; skip the tile's list for the alert; take a link
    /// that didn't open for the pane.
    #[test]
    fn a_press_for_other_apps_asks_as_its_macos_gives_the_permission() {
        let (tile, list, choose) = (Guide::Tile, Guide::List, Guide::Choose);
        for (pane, has_tile, guide) in [
            (ControlPane::Accessibility, true, tile),
            (ControlPane::Accessibility, false, list),
            (ControlPane::DeviceControl, true, tile),
            (ControlPane::DeviceControl, false, list),
        ] {
            assert_eq!(control_guide(pane, || has_tile), guide, "{pane:?}");
        }
        let unprepared = || panic!("macOS 27.3 has nothing to drag");
        assert_eq!(control_guide(ControlPane::Override, unprepared), choose);

        let opens: fn() -> bool = || true;
        let fails: fn() -> bool = || false;
        let alert = (Ok(Route::Handed), vec!["request"]);
        let listed = |guide| (Ok(Route::Settings(guide)), vec!["open"]);
        let chooser = (Ok(Route::Settings(choose)), vec!["request", "open"]);
        for (how, guide, opens, led) in [
            (How::Main, list, opens, alert.clone()),
            (How::Main, tile, opens, listed(tile)),
            (How::Request, tile, opens, alert),
            (How::Settings, list, opens, listed(list)),
            (How::Settings, tile, opens, listed(tile)),
            (
                How::Settings,
                list,
                fails,
                (Err(Refused::Unopened), vec!["open"]),
            ),
            (How::Main, choose, opens, chooser.clone()),
            (How::Settings, choose, opens, chooser),
            (How::Request, choose, opens, (Err(Refused::Spent), vec![])),
        ] {
            assert_eq!(control(how, guide, opens), led, "{how:?} {guide:?}");
        }
    }

    /// On macOS 27.3 the request is out before the pane's link is tried, so a link that fails
    /// leaves the row asked for, where a link that fails before any request leaves it as it was.
    /// Mutation: report the request that went out as never sent.
    #[test]
    fn a_request_sent_before_a_link_that_failed_still_counts_as_asked() {
        use kumochi_shell_core::grants::{Effect, Grants, Page, Witness};
        let fails: fn() -> bool = || false;
        let witness = |guide| {
            let (led, calls) = control(How::Settings, guide, fails);
            let off = Seen {
                access: Access::Off,
                offer: Offer::Settings,
            };
            let mut machine = Grants::new(&[Grant::Control]);
            let row = |machine: &Grants| machine.row(Grant::Control).expect("the row");
            let read = |machine: &mut Grants, effects: Vec<Effect>| {
                let [Effect::Read(Grant::Control, read)] = effects[..] else {
                    panic!("one read, got {effects:?}");
                };
                machine.read(Grant::Control, read, Some(off), Page::Current)
            };
            let effects = machine.refresh(&[Grant::Control]);
            read(&mut machine, effects);
            let effects = machine.press(Grant::Control, row(&machine).revision, How::Settings);
            let [Effect::Ask(id, ..)] = read(&mut machine, effects)[..] else {
                panic!("the ask");
            };
            machine.asked(id, led);
            (calls, led, row(&machine).witness)
        };
        assert_eq!(
            witness(Guide::Choose),
            (vec!["request", "open"], Ok(Route::Handed), Witness::Asked)
        );
        assert_eq!(
            witness(Guide::List),
            (vec!["open"], Err(Refused::Unopened), Witness::None)
        );
    }

    /// One chosen app already makes macOS 27.3 say the process is trusted, so only its answer
    /// about every app is allowed, and without that answer the row can't say. Mutations: take
    /// trusted for allowed on 27.3; call an older macOS's trust unknown; offer macOS's alert where
    /// it shows none.
    #[test]
    fn a_read_for_other_apps_tells_all_some_none_or_nothing() {
        let (older, scoped) = (ControlPane::Accessibility, ControlPane::Override);
        let seen = |access, offer| Some(Seen { access, offer });
        for (trusted, all, pane, read) in [
            (false, None, older, seen(Access::Off, Offer::Prompt)),
            (true, None, older, seen(Access::On, Offer::Prompt)),
            (
                true,
                None,
                ControlPane::DeviceControl,
                seen(Access::On, Offer::Prompt),
            ),
            (false, None, scoped, seen(Access::Off, Offer::Settings)),
            (true, Some(true), scoped, seen(Access::On, Offer::Settings)),
            (
                true,
                Some(false),
                scoped,
                seen(Access::Limited, Offer::Settings),
            ),
            (true, None, scoped, None),
        ] {
            assert_eq!(
                control_seen(ControlAccess { trusted, all, pane }),
                read,
                "trusted {trusted} all {all:?} {pane:?}"
            );
        }
    }

    /// Mutation: open Input Monitoring's list again whichever row's handoff is open.
    #[test]
    fn show_system_settings_opens_the_pressed_row_s_own_list() {
        assert_eq!(pane(Grant::Keys), Pane::InputMonitoring);
        assert_eq!(pane(Grant::Control), Pane::Control);
        assert_eq!(pane(Grant::Screen), Pane::ScreenRecording);
        assert_eq!(pane(Grant::Microphone), Pane::Microphone);
    }

    #[test]
    fn microphone_asks_only_for_a_live_unanswered_press_in_a_prepared_shell() {
        use permission::Permission::{Denied, Granted, Undetermined};

        assert!(Mac::GATED.contains(&Grant::Microphone));
        for (permission, access, offer) in [
            (Undetermined, Access::Off, Offer::Prompt),
            (Denied, Access::Off, Offer::Settings),
            (Granted, Access::On, Offer::Settings),
        ] {
            assert_eq!(microphone::seen(permission), Seen { access, offer });
        }

        let attempts = Attempts::new();
        let (id, _) = two_attempts();
        let route = |how, read, prepared, retire| {
            attempts.serve(id, Grant::Microphone);
            microphone::press(
                &attempts,
                id,
                || {
                    if retire {
                        attempts.retire(id);
                    }
                    microphone::prepare(how, read, || prepared)
                },
                |_| panic!("no dialog"),
                |_| -> Option<fn()> { panic!("must not ask") },
                || {
                    assert_eq!(read, Some(Denied));
                    assert!(!retire);
                    true
                },
            )
        };
        let main = |read, prepared| route(How::Main, read, prepared, false);
        assert_eq!(main(None, true), Some(Err(Refused::Unprepared)));
        assert_eq!(
            main(Some(Undetermined), false),
            Some(Err(Refused::Unprepared))
        );
        assert_eq!(
            route(How::Settings, Some(Undetermined), true, false),
            Some(Err(Refused::Unopened))
        );
        assert_eq!(
            route(How::Settings, Some(Denied), true, false),
            Some(Ok(Route::Settings(Guide::Switch)))
        );
        assert_eq!(
            route(How::Request, Some(Denied), true, false),
            Some(Err(Refused::Spent))
        );
        for read in [Undetermined, Denied] {
            assert_eq!(route(How::Main, Some(read), true, true), None);
        }
        attempts.serve(id, Grant::Microphone);
        assert_eq!(
            microphone::press(
                &attempts,
                id,
                || Ok(Undetermined),
                |_| panic!("retired before the prompt was ready"),
                |_| {
                    attempts.retire(id);
                    Some(|| panic!("retired before the prompt was ready"))
                },
                || panic!("not denied"),
            ),
            None
        );
    }

    #[test]
    fn immediate_and_deferred_microphone_answers_follow_their_own_prompt() {
        use permission::Permission::{Granted, Undetermined};

        let attempts = Attempts::new();
        let (first, second) = two_attempts();
        let (send, reports) = mpsc::channel();
        for (id, granted) in [(first, false), (second, true)] {
            attempts.serve(id, Grant::Microphone);
            let send = send.clone();
            let mut deferred = None;
            let route = microphone::press(
                &attempts,
                id,
                || microphone::prepare(How::Main, Some(Undetermined), || true),
                move |report| send.send(report).unwrap(),
                |answer| {
                    Some(|| {
                        if granted {
                            deferred = Some(answer);
                        } else {
                            answer(false);
                        }
                    })
                },
                || panic!("the answer never opens Settings"),
            );
            assert_eq!(route, None, "the worker must not report the prompt twice");
            assert_eq!(
                reports.try_recv(),
                Ok(GrantReport::Asked(id, Ok(Route::Prompt)))
            );
            if let Some(answer) = deferred {
                assert!(reports.try_recv().is_err());
                attempts.retire(id);
                std::thread::spawn(move || answer(true)).join().unwrap();
            }
            let access = if granted { Access::On } else { Access::Off };
            assert_eq!(
                reports.try_recv(),
                Ok(GrantReport::MicrophoneAnswered(id, access))
            );
            assert!(reports.try_recv().is_err());
        }
        attempts.serve(second, Grant::Microphone);
        assert_eq!(
            microphone::press(
                &attempts,
                second,
                || microphone::prepare(How::Main, Some(Granted), || panic!("no usage read")),
                move |report| send.send(report).unwrap(),
                |_| -> Option<fn()> { panic!("already allowed") },
                || panic!("already allowed"),
            ),
            None
        );
        assert_eq!(
            reports.try_recv(),
            Ok(GrantReport::MicrophoneAnswered(second, Access::On))
        );
    }

    /// macOS shows Screen Recording's alert once a launch and no read says whether it still can,
    /// so every read offers it and the machine keeps the count. Each ask is carried out by the
    /// Screen arm itself, with the system's calls faked. Without a tile the first Allow asks
    /// macOS and every press after it only opens the list. With one, Allow opens the list, and
    /// Ask macOS instead there asks once, without a new read, and leaves the handoff open.
    /// Mutations: read off as only Settings; refuse every Screen press as unopened; ask as
    /// macOS 27.3's other apps do; ask macOS for Open Settings.
    #[test]
    fn screen_recording_asks_macos_once_a_launch_and_then_opens_its_list() {
        use kumochi_shell_core::grants::{Effect, Grants, Open, Page, Witness};
        let off = Seen {
            access: Access::Off,
            offer: Offer::Prompt,
        };
        assert_eq!(screen_seen(Access::Off), off);

        let attempts = Attempts::new();
        let row = |machine: &Grants| machine.row(Grant::Screen).expect("the row");
        let read = |machine: &mut Grants, effects: Vec<Effect>| {
            let [Effect::Read(Grant::Screen, read)] = effects[..] else {
                panic!("one read, got {effects:?}");
            };
            let seen = Some(screen_seen(Access::Off));
            machine.read(Grant::Screen, read, seen, Page::Current)
        };
        // The machine's ask as the Screen arm carries it out: where it led, and its calls.
        let carry = |machine: &mut Grants, effects: Vec<Effect>, tile: fn() -> bool| {
            let [Effect::Ask(id, Grant::Screen, how)] = effects[..] else {
                panic!("the ask, got {effects:?}");
            };
            attempts.serve(id, Grant::Screen);
            let calls = RefCell::new(Vec::new());
            let led = screen_press(
                &attempts,
                id,
                how,
                tile,
                || calls.borrow_mut().push("request"),
                || {
                    calls.borrow_mut().push("open");
                    true
                },
            )
            .expect("a live attempt");
            machine.asked(id, led);
            (led, calls.into_inner())
        };
        let press = |machine: &mut Grants, how: How, tile: fn() -> bool| {
            let effects = machine.press(Grant::Screen, row(machine).revision, how);
            let effects = read(machine, effects);
            carry(machine, effects, tile)
        };
        let fresh = || {
            let mut machine = Grants::new(&[Grant::Screen]);
            let effects = machine.refresh(&[Grant::Screen]);
            read(&mut machine, effects);
            assert!(row(&machine).prompt);
            machine
        };
        let tile: fn() -> bool = || true;
        let none: fn() -> bool = || false;
        let listed = |guide| (Ok(Route::Settings(guide)), vec!["open"]);
        let alert = (Ok(Route::Handed), vec!["request"]);

        let mut machine = fresh();
        assert_eq!(press(&mut machine, How::Main, none), alert);
        assert_eq!(
            (row(&machine).prompt, row(&machine).witness),
            (false, Witness::Asked)
        );
        assert_eq!(press(&mut machine, How::Main, none), listed(Guide::List));

        let mut machine = fresh();
        assert_eq!(press(&mut machine, How::Main, tile), listed(Guide::Tile));
        assert!(row(&machine).prompt, "opening the list asks nothing");
        let effects = machine.press(Grant::Screen, row(&machine).revision, How::Request);
        assert_eq!(carry(&mut machine, effects, tile), alert);
        let after = row(&machine);
        assert!(matches!(after.open, Some((_, Open::Settings(Guide::Tile)))));
        assert!(!after.prompt);
        assert_eq!(
            machine.press(Grant::Screen, after.revision, How::Request),
            []
        );

        let mut machine = fresh();
        assert_eq!(
            press(&mut machine, How::Settings, none),
            listed(Guide::List)
        );
        assert!(row(&machine).prompt, "opening the list asks nothing");
    }

    /// The Mac's own list gives Screen Recording a row exactly while the build captures
    /// displays. Mutations: leave Screen Recording out of the Mac's list; keep its row whatever
    /// the build captures.
    #[test]
    fn the_mac_s_screen_recording_row_rides_the_capture_switch() {
        use kumochi_shell_core::presence::role::{Capability, Reason, Report};

        use crate::platform::shell::Shell;
        let row = |displays| {
            Shell::usable_grants(Mac::GATED, Report::wired(&[]), displays)
                .row(Grant::Screen)
                .is_some()
        };
        assert!(row(Capability::Available));
        assert!(!row(Capability::Unavailable(Reason::NoBackend)));
    }

    /// Two attempt ids from the machine, the second newer.
    fn two_attempts() -> (AttemptId, AttemptId) {
        use kumochi_shell_core::grants::{End, Grants};
        let mut grants = Grants::new(&[Grant::Keys]);
        let mut open = || {
            grants.press(
                Grant::Keys,
                grants.row(Grant::Keys).expect("the row").revision,
                How::Main,
            );
            let (id, _) = grants
                .row(Grant::Keys)
                .and_then(|row| row.open)
                .expect("an attempt");
            grants.end(id, End::NotNow);
            id
        };
        (open(), open())
    }

    /// A due read queued while the helper showed starts only if it still shows then: hidden, or
    /// once another attempt's follow replaced it, it reads nothing and says so; the word of an
    /// attempt no longer followed changes nothing. Mutations: read whatever shows; take the
    /// helper's word for any attempt.
    #[test]
    fn a_queued_due_read_starts_only_while_its_helper_shows() {
        use kumochi_shell_core::grants::{Effect, Grants};
        let _statics = statics();
        let (id, other) = two_attempts();
        let mut grants = Grants::new(&[Grant::Keys]);
        let revision = grants.row(Grant::Keys).expect("the row").revision;
        let [Effect::Read(_, read)] = grants.press(Grant::Keys, revision, How::Main)[..] else {
            panic!("one read");
        };
        let seen = Seen {
            access: Access::On,
            offer: Offer::Settings,
        };
        let poll = || {
            let mut asked = false;
            let told = polled(id, Grant::Keys, read, |_| {
                asked = true;
                Some(seen)
            });
            (told, asked)
        };
        let unread = || (GrantReport::Unread(Grant::Keys, read), false);
        let (_wakes, _followed) = listening(id);
        Mac::helper_shown(other, true);
        assert_eq!(poll(), unread(), "another attempt's word");
        Mac::helper_shown(id, true);
        assert_eq!(
            poll(),
            (GrantReport::Read(Grant::Keys, read, Some(seen)), true)
        );
        Mac::helper_shown(id, false);
        assert_eq!(poll(), unread(), "hidden");
        Mac::helper_shown(id, true);
        let (_wakes, _replaced) = listening(other);
        Mac::helper_shown(other, true);
        assert_eq!(poll(), unread(), "replaced");
    }

    /// The backend's statics, held by one test at a time.
    fn statics() -> MutexGuard<'static, ()> {
        static HELD: Mutex<()> = Mutex::new(());
        HELD.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows attempt `id` as `start_following` does, with no notices: its wakes, from any
    /// thread, reach the returned receiver until the guard lets the follow go.
    fn listening(id: AttemptId) -> (mpsc::Receiver<Wake>, impl Drop) {
        struct Retired(AttemptId);
        impl Drop for Retired {
            fn drop(&mut self) {
                let mut following = following();
                if following
                    .as_ref()
                    .is_some_and(|following| following.id == self.0)
                {
                    *following = None;
                }
            }
        }
        let (wake, wakes) = mpsc::channel();
        *following() = Some(Following {
            id,
            wakes: Some(wake),
            shown: false,
        });
        (wakes, Retired(id))
    }

    thread_local! {
        static ENGINE_TURN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// A root that runs the test's `ENGINE_TURN` as it mounts, in the engine's turn.
    struct Turn;

    impl Component for Turn {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            if let Some(turn) = ENGINE_TURN.take() {
                turn();
            }
            view()
        }
    }

    /// Runs `turn` in one engine turn, and gives back what it queued for the main thread, in
    /// order and not run yet, as `AppKit` holds it while the engine goes on.
    fn engine_turn(turn: impl FnOnce() + 'static) -> Vec<MainThreadTask> {
        ENGINE_TURN.set(Some(Box::new(turn)));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(10.0), Points(10.0)));
        core.mount_root(&Root::new::<Turn>(|| ()));
        assert!(core.commit().is_some(), "the turn ran");
        core.take_main_thread_tasks()
    }

    /// Whatever `follow_from_main` tells, sent on; the receiver disconnects once nothing holds it,
    /// which says the follow's thread ended or never started.
    fn told() -> (
        impl Fn(GrantReport) + Send + 'static,
        mpsc::Receiver<GrantReport>,
    ) {
        let (tell, told) = mpsc::channel();
        let tell = move |report| {
            tell.send(report).ok();
        };
        (tell, told)
    }

    /// The engine retires a follow before the main thread runs its start: the start finds it gone
    /// and drops all it was given, so no thread samples or waits on its behalf. A newer follow,
    /// with an older attempt retired after it in the same turn, starts and follows until it's
    /// retired in turn. Mutations: start whatever was queued, as a start did when the engine
    /// retired its attempt before `AppKit` ran it; retire whichever follow runs.
    #[test]
    fn a_follow_retired_before_the_main_thread_starts_it_never_starts() {
        let _statics = statics();
        let (id, newer) = two_attempts();
        let wait = Duration::from_secs(5);
        let (tell, retired) = told();
        let queued = engine_turn(move || {
            follow_from_main(tell, id, RUNNING);
            Mac::retire(id);
        });
        queued.into_iter().for_each(MainThreadTask::run);
        assert_eq!(
            retired.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected),
            "nothing follows the retired attempt"
        );
        let (tell, following) = told();
        let queued = engine_turn(move || {
            follow_from_main(tell, newer, RUNNING);
            Mac::retire(id);
        });
        queued.into_iter().for_each(MainThreadTask::run);
        assert_eq!(
            following.recv_timeout(wait),
            Ok(GrantReport::Anchor(newer, Some(SETTINGS)))
        );
        engine_turn(move || Mac::retire(newer))
            .into_iter()
            .for_each(MainThreadTask::run);
        assert_eq!(
            following.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected),
            "retired, its thread ends"
        );
    }

    /// A Show whose link opened again wakes the follow from the permissions worker itself, a plain
    /// thread with no `NativeShell` engine, and the worker goes on; no pending reopen, a failed one
    /// or a retired attempt wakes nothing. Mutation: hop to the main thread through the engine's
    /// `run_on_main_thread`, which panics there.
    #[test]
    fn a_show_that_opened_wakes_the_follow_from_the_worker() {
        static ATTEMPTS: Attempts = Attempts::new();
        let _statics = statics();
        let (id, _) = two_attempts();
        let (wakes, _following) = listening(id);
        ATTEMPTS.serve(id, Grant::Keys);
        assert_eq!(ATTEMPTS.want_reopen(id), Some(Grant::Keys));
        // Each job runs on the worker; a later job's run says the earlier one is done.
        let on_worker = |job: Job| {
            let worker = worker().expect("a worker");
            worker.send(job).unwrap();
            let (done, finished) = mpsc::channel();
            worker
                .send(Box::new(move || {
                    done.send(()).ok();
                }))
                .unwrap();
            assert_eq!(
                finished.recv_timeout(Duration::from_secs(5)),
                Ok(()),
                "the worker still takes jobs"
            );
        };
        on_worker(Box::new(move || shown_again(&ATTEMPTS, id, || true)));
        assert_eq!(wakes.try_recv(), Ok(Wake::Show));
        on_worker(Box::new(move || shown_again(&ATTEMPTS, id, || true)));
        assert_eq!(ATTEMPTS.want_reopen(id), Some(Grant::Keys));
        on_worker(Box::new(move || shown_again(&ATTEMPTS, id, || false)));
        assert_eq!(ATTEMPTS.want_reopen(id), Some(Grant::Keys));
        ATTEMPTS.retire(id);
        on_worker(Box::new(move || shown_again(&ATTEMPTS, id, || true)));
        assert_eq!(
            wakes.try_recv(),
            Err(mpsc::TryRecvError::Empty),
            "no reopen pending, a failed one, or a retired attempt's wakes nothing"
        );
    }

    /// The helper's word that it shows, told on the engine's thread, reaches the follow on its own
    /// and makes the grant due; its word that it hides stops that. Another attempt's word changes
    /// nothing. Mutation: wake through the main thread's follow, which the engine can't see.
    #[test]
    fn the_helper_s_word_from_the_engine_reaches_its_follow() {
        let _statics = statics();
        let (id, other) = two_attempts();
        let (wakes, _following) = listening(id);
        let engine = std::thread::spawn(move || {
            Mac::helper_shown(id, true);
            Mac::helper_shown(other, true);
            Mac::helper_shown(id, false);
        });
        assert!(engine.join().is_ok());
        Mac::helper_shown(other, false);
        let woke: Vec<_> = wakes.try_iter().collect();
        assert_eq!(woke, [Wake::Visible(true), Wake::Visible(false)]);
        let start = Instant::now();
        let (mut follower, _) = followed(id, start);
        assert_eq!(
            follower.turn(ms(start, 210), Some(woke[0]), &RUNNING),
            [GrantReport::Due(id)]
        );
        assert_eq!(follower.turn(ms(start, 220), Some(woke[1]), &RUNNING), []);
        assert_eq!(ticks(&mut follower, start, 250, 2000, &RUNNING), []);
    }

    /// What a press did: prepared the tile and read, made the request, opened the link.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    struct Calls {
        read: bool,
        request: bool,
        open: bool,
    }

    /// A press on the other apps' row carried out as the worker does, with what else happens
    /// while the tile is prepared and the grant read, and while the request is made.
    fn carried(
        attempts: &Attempts,
        id: AttemptId,
        pane: ControlPane,
        during_ready: impl FnOnce(),
        during_request: impl FnOnce(),
    ) -> (Option<Result<Route, Refused>>, Calls) {
        let calls = RefCell::new(Calls::default());
        let asked = carry_out(
            attempts,
            id,
            || {
                control_guide(pane, || {
                    calls.borrow_mut().read = true;
                    during_ready();
                    false
                })
            },
            |guide, live| {
                control_route(
                    How::Main,
                    guide,
                    || {
                        calls.borrow_mut().request = true;
                        during_request();
                    },
                    live,
                    || {
                        calls.borrow_mut().open = true;
                        true
                    },
                )
            },
        );
        (asked, calls.into_inner())
    }

    #[test]
    fn a_stuck_worker_has_one_pending_read_per_grant() {
        static READS: Reads = Reads::new();
        let (send, worker) = mpsc::channel();
        let (report, heard) = mpsc::channel();
        let queue = |grant, value| {
            let report = report.clone();
            READS.queue(
                grant,
                PendingRead {
                    run: Box::new(move || report.send(value).unwrap()),
                    failed: Box::new(|| panic!("the worker is alive")),
                },
                &send,
            );
        };
        for (grant, value) in [(Grant::Keys, 1), (Grant::Microphone, 2), (Grant::Keys, 3)] {
            queue(grant, value);
        }
        let queued: Vec<_> = worker.try_iter().collect();
        assert_eq!(queued.len(), 2, "one queued job for each grant");
        for read in queued {
            read();
        }
        let mut values: Vec<_> = heard.try_iter().collect();
        values.sort_unstable();
        assert_eq!(values, [2, 3], "only the newest read of each grant runs");
        queue(Grant::Keys, 4);
        worker.try_recv().unwrap()();
        assert_eq!(heard.try_recv(), Ok(4));
    }

    #[test]
    fn a_stopped_worker_reports_the_latest_pending_read_as_failed() {
        use kumochi_shell_core::grants::{Effect, Grants as Machine};

        static READS: Reads = Reads::new();
        let (send, worker) = mpsc::channel();
        let (report, heard) = mpsc::channel();
        let mut machine = Machine::new(&[Grant::Keys]);
        let [Effect::Read(Grant::Keys, old)] = machine.refresh(&[Grant::Keys])[..] else {
            panic!("the first read");
        };
        machine.unread(Grant::Keys, old);
        let [Effect::Read(Grant::Keys, latest)] = machine.refresh(&[Grant::Keys])[..] else {
            panic!("the replacement read");
        };
        for id in [old, latest] {
            let report = report.clone();
            queue_read_on(
                &READS,
                Some(&send),
                move |answer| report.send(answer).unwrap(),
                Grant::Keys,
                id,
                || panic!("the worker must have stopped before reading"),
            );
        }
        assert!(matches!(heard.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(worker);
        assert!(matches!(
            heard.try_recv(),
            Ok(GrantReport::Read(Grant::Keys, id, None)) if id == latest
        ));
        assert!(
            heard.try_recv().is_err(),
            "the replaced read does not report"
        );
        machine.read(
            Grant::Keys,
            latest,
            None,
            kumochi_shell_core::grants::Page::Current,
        );
        let [Effect::Read(Grant::Keys, retry)] = machine.refresh(&[Grant::Keys])[..] else {
            panic!("the retry");
        };
        queue_read_on(
            &READS,
            Some(&send),
            move |answer| report.send(answer).unwrap(),
            Grant::Keys,
            retry,
            || panic!("the receiver is already gone"),
        );
        assert!(matches!(
            heard.try_recv(),
            Ok(GrantReport::Read(Grant::Keys, id, None)) if id == retry
        ));
        assert!(heard.try_recv().is_err(), "the retry reports only once");
    }

    #[test]
    fn a_worker_that_cannot_start_logs_once_off_the_caller() {
        let slot = OnceLock::new();
        let (log, reports) = mpsc::channel();
        let another = log.clone();
        assert!(
            worker_in(
                &slot,
                || Err(std::io::ErrorKind::WouldBlock.into()),
                move || log.send(std::thread::current().id()).unwrap()
            )
            .is_none()
        );
        assert!(
            worker_in(
                &slot,
                || panic!("a failed worker isn't started again"),
                move || another.send(std::thread::current().id()).unwrap()
            )
            .is_none()
        );
        let wait = Duration::from_secs(5);
        assert_ne!(
            reports.recv_timeout(wait).expect("one warning"),
            std::thread::current().id()
        );
        assert_eq!(
            reports.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    /// An attempt retired before its job runs, or while its job prepares the tile and reads,
    /// reaches nothing and tells nothing. One retired while macOS 27.3's request is made opens
    /// no pane after it. Mutations: drop any claim; prepare the tile before the first claim or
    /// after the last.
    #[test]
    fn a_retired_attempt_never_reaches_the_system() {
        let (id, _) = two_attempts();
        let (older, scoped) = (ControlPane::Accessibility, ControlPane::Override);
        let attempts = Attempts::new();
        let retire = || attempts.retire(id);
        attempts.serve(id, Grant::Control);
        attempts.retire(id);
        assert_eq!(
            carried(&attempts, id, older, || {}, || {}),
            (None, Calls::default())
        );
        attempts.serve(id, Grant::Control);
        let read_only = Calls {
            read: true,
            ..Calls::default()
        };
        assert_eq!(
            carried(&attempts, id, older, retire, || {}),
            (None, read_only)
        );
        attempts.serve(id, Grant::Control);
        let asked = Calls {
            read: true,
            request: true,
            open: false,
        };
        assert_eq!(
            carried(&attempts, id, older, || {}, || {}),
            (Some(Ok(Route::Handed)), asked)
        );
        let requested = Calls {
            read: false,
            request: true,
            open: false,
        };
        assert_eq!(
            carried(&attempts, id, scoped, || {}, retire),
            (Some(Ok(Route::Handed)), requested),
            "ended between the request and the link"
        );
        attempts.serve(id, Grant::Control);
        let opened = Calls {
            open: true,
            ..requested
        };
        assert_eq!(
            carried(&attempts, id, scoped, || {}, || {}),
            (Some(Ok(Route::Settings(Guide::Choose))), opened)
        );
    }

    /// A newer attempt replaces the one before it, and retiring the older id leaves it served.
    /// Mutations: retire whatever is served; keep serving the replaced attempt.
    #[test]
    fn only_the_newest_attempt_is_served() {
        let (older, newer) = two_attempts();
        let attempts = Attempts::new();
        attempts.serve(older, Grant::Keys);
        attempts.serve(newer, Grant::Keys);
        assert!(!attempts.claim(older));
        attempts.retire(older);
        assert!(attempts.claim(newer));
    }

    /// Show pressed again and again behind a busy worker reopens the link once, and none once
    /// the attempt is retired. Mutations: queue a reopen per press; reopen for a retired attempt.
    #[test]
    fn repeated_shows_reopen_the_link_once() {
        let (id, _) = two_attempts();
        let attempts = Attempts::new();
        assert_eq!(attempts.want_reopen(id), None, "nothing served");
        attempts.serve(id, Grant::Keys);
        assert_eq!(attempts.want_reopen(id), Some(Grant::Keys));
        assert_eq!(attempts.want_reopen(id), None, "one reopen already waits");
        let opened = Cell::new(0);
        let open = || {
            opened.set(opened.get() + 1);
            true
        };
        reopen(&attempts, id, open);
        reopen(&attempts, id, open);
        assert_eq!(opened.get(), 1);
        assert_eq!(attempts.want_reopen(id), Some(Grant::Keys));
        attempts.retire(id);
        reopen(&attempts, id, open);
        assert_eq!(opened.get(), 1);
    }

    const SETTINGS: Area = Area {
        x: 500.0,
        y: 200.0,
        width: 715.0,
        height: 600.0,
    };

    const WINDOW: Window = Window {
        id: 7,
        layer: 0,
        bounds: SETTINGS,
        on_screen: true,
    };

    /// System Settings as a test lists it: whether it's in front, its process while it runs, and
    /// its one window.
    struct Listed {
        front: bool,
        owner: Option<i32>,
        window: Option<Window>,
    }

    impl Sample for Listed {
        fn front(&self) -> bool {
            self.front
        }

        fn owner(&self) -> Option<i32> {
            self.owner
        }

        fn windows(&self, owner: i32) -> Option<Vec<Window>> {
            Some(
                self.window
                    .filter(|_| self.owner == Some(owner))
                    .into_iter()
                    .collect(),
            )
        }

        fn window(&self, owner: i32, id: u32) -> Option<Window> {
            self.window
                .filter(|window| self.owner == Some(owner) && window.id == id)
        }
    }

    const RUNNING: Listed = Listed {
        front: true,
        owner: Some(41),
        window: Some(WINDOW),
    };

    /// System Settings running behind another app.
    const BEHIND: Listed = Listed {
        front: false,
        ..RUNNING
    };

    fn ms(start: Instant, after: u64) -> Instant {
        start + Duration::from_millis(after)
    }

    /// The follow's own clock from `from` to `to` ms, a tick every 50 ms, and what it told.
    fn ticks(
        follower: &mut Follower,
        start: Instant,
        from: u64,
        to: u64,
        listed: &Listed,
    ) -> Vec<GrantReport> {
        (from..=to)
            .step_by(50)
            .flat_map(|after| follower.turn(ms(start, after), None, listed))
            .collect()
    }

    /// A follow found and shown at `start` plus 200 ms, with what it told on the way.
    fn followed(id: AttemptId, start: Instant) -> (Follower, Vec<GrantReport>) {
        let mut follower = Follower::new(id, start, true, false);
        let told = ticks(&mut follower, start, 0, 200, &RUNNING);
        (follower, told)
    }

    /// The follow scans for the window, looks at it and tells where it is once it's still; the
    /// grant is due a read once the helper says it shows there. Mutations: tell nothing; never
    /// say a read is due; say it before the helper shows.
    #[test]
    fn a_follow_tells_where_the_window_is_and_when_a_read_is_due() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let (mut follower, told) = followed(id, start);
        assert_eq!(told, [GrantReport::Anchor(id, Some(SETTINGS))]);
        assert_eq!(
            follower.turn(ms(start, 210), Some(Wake::Visible(true)), &RUNNING),
            [GrantReport::Due(id)]
        );
    }

    /// Another app coming forward hides the helper, and System Settings coming back shows it once
    /// still again; a notice that changes nothing tells nothing, and a Space change looks afresh.
    /// Mutations: act on every notice; ignore a fresh one.
    #[test]
    fn the_workspace_s_notices_hide_and_return_the_helper() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let (mut follower, _) = followed(id, start);
        let mut wake = |after, front, fresh| {
            follower.turn(
                ms(start, after),
                Some(Wake::Front { fresh }),
                &Listed { front, ..RUNNING },
            )
        };
        assert_eq!(wake(300, true, false), [], "already in front");
        assert_eq!(wake(310, true, false), [], "nothing changed");
        assert_eq!(
            wake(400, false, false),
            [GrantReport::Anchor(id, None)],
            "another app came forward"
        );
        assert_eq!(wake(410, false, false), []);
        assert_eq!(wake(500, true, false), [], "back, waiting to settle");
        let (mut moved, _) = followed(id, start);
        assert_eq!(
            moved.turn(ms(start, 300), Some(Wake::Front { fresh: true }), &RUNNING),
            [GrantReport::Anchor(id, None)],
            "a Space change looks afresh"
        );
    }

    /// A link that opened needn't have brought System Settings forward: nothing is looked at or
    /// shown until it's seen in front. Mutation: start as if in front.
    #[test]
    fn the_follow_waits_until_system_settings_is_seen_in_front() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let mut follower = Follower::new(id, start, false, false);
        assert_eq!(ticks(&mut follower, start, 0, 500, &RUNNING), []);
        let front = Wake::Front { fresh: false };
        assert_eq!(follower.turn(ms(start, 600), Some(front), &RUNNING), []);
        assert_eq!(
            ticks(&mut follower, start, 600, 800, &RUNNING),
            [GrantReport::Anchor(id, Some(SETTINGS))]
        );
    }

    /// System Settings quitting ends the follow whether it was in front or behind another app;
    /// another process's quit changes nothing; and a System Settings launched later is never taken
    /// for the one followed. Mutations: ignore a quit while behind, or before System Settings was
    /// seen; end on another System Settings' quit; follow whichever System Settings runs.
    #[test]
    fn system_settings_quitting_ends_the_follow_in_front_or_behind() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let behind = Wake::Front { fresh: false };
        let (mut follower, _) = followed(id, start);
        assert_eq!(
            follower.turn(ms(start, 300), Some(Wake::Quit(42)), &RUNNING),
            [],
            "another System Settings"
        );
        assert_eq!(
            follower.turn(ms(start, 310), Some(behind), &BEHIND),
            [GrantReport::Anchor(id, None)]
        );
        assert_eq!(
            follower.turn(ms(start, 400), Some(Wake::Quit(41)), &RUNNING),
            [GrantReport::Gone(id)],
            "quit while behind"
        );
        let (mut front, _) = followed(id, start);
        assert_eq!(
            front.turn(ms(start, 300), Some(Wake::Quit(41)), &RUNNING),
            [GrantReport::Gone(id)],
            "quit in front"
        );
        let mut unseen = Follower::new(id, start, false, false);
        assert_eq!(
            unseen.turn(ms(start, 100), Some(Wake::Quit(41)), &RUNNING),
            [GrantReport::Gone(id)],
            "quit before it was ever seen in front"
        );
        let (mut relaunched, _) = followed(id, start);
        let later = Listed {
            owner: Some(42),
            ..RUNNING
        };
        assert_eq!(
            ticks(&mut relaunched, start, 400, 2000, &later),
            [GrantReport::Anchor(id, None), GrantReport::Gone(id)],
            "the new process's window is never followed"
        );
    }

    /// Show System Settings that opened the link again: a minimized window, with System Settings
    /// still in front, is looked at again; behind another app, nothing is looked at until it comes
    /// forward. Mutations: ignore Show for a followed window; look while behind.
    #[test]
    fn show_looks_again_only_with_system_settings_in_front() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let (mut follower, _) = followed(id, start);
        let minimized = Listed {
            window: Some(Window {
                on_screen: false,
                ..WINDOW
            }),
            ..RUNNING
        };
        assert_eq!(
            ticks(&mut follower, start, 400, 400, &minimized),
            [GrantReport::Anchor(id, None)]
        );
        assert_eq!(
            ticks(&mut follower, start, 450, 1000, &RUNNING),
            [],
            "not looked at"
        );
        assert_eq!(
            follower.turn(ms(start, 1000), Some(Wake::Show), &RUNNING),
            []
        );
        assert_eq!(
            ticks(&mut follower, start, 1000, 1200, &RUNNING),
            [GrantReport::Anchor(id, Some(SETTINGS))]
        );
        let mut abandoned = Follower::new(id, start, true, false);
        let empty = Listed {
            window: None,
            ..RUNNING
        };
        assert_eq!(ticks(&mut abandoned, start, 0, 3500, &empty), []);
        assert_eq!(
            abandoned.turn(ms(start, 4000), Some(Wake::Show), &BEHIND),
            []
        );
        assert_eq!(
            ticks(&mut abandoned, start, 4000, 4500, &RUNNING),
            [],
            "behind"
        );
    }

    /// Show that finds System Settings in front before the workspace says so starts the looks, and
    /// that word, arriving after, changes nothing; a later word that another app came forward
    /// hides the helper. Mutation: keep the front the follow started with on Show, so the word
    /// after it is dropped as unchanged and the helper never returns.
    #[test]
    fn show_seen_in_front_before_the_workspace_s_word_starts_the_looks() {
        let (id, _) = two_attempts();
        let start = Instant::now();
        let mut follower = Follower::new(id, start, false, false);
        assert_eq!(
            follower.turn(ms(start, 100), Some(Wake::Show), &RUNNING),
            []
        );
        let front = Some(Wake::Front { fresh: false });
        assert_eq!(follower.turn(ms(start, 110), front, &RUNNING), []);
        assert_eq!(
            ticks(&mut follower, start, 150, 400, &RUNNING),
            [GrantReport::Anchor(id, Some(SETTINGS))]
        );
        assert_eq!(
            follower.turn(ms(start, 500), front, &BEHIND),
            [GrantReport::Anchor(id, None)]
        );
    }
}
