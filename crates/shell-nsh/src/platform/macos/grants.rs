//! The Mac's permissions: Input Monitoring, read and asked for on one worker thread, so a hung
//! system call holds that thread and never multiplies them. The fixed link is opened here; Chat's
//! link allowlist isn't widened. How it fits: docs/development/permissions.md.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use kumochi_shell_core::grants::follow::{Follow, Look, Told, Window};
use kumochi_shell_core::grants::{
    Access, AttemptId, Grant, Guide, How, Offer, ReadId, Refused, Route, Seen,
};
use kumochi_shell_core::platform::macos::keys::{self, ListenAccess};
use kumochi_shell_core::platform::macos::{privacy, settings_window};
use nsh_core::element::run_on_main_thread;
use nsh_platform_macos::objc2::rc::autoreleasepool;

use super::Mac;
use crate::platform::{GrantReport, Grants};

type Job = Box<dyn FnOnce() + Send>;

/// The one worker, started on first use; none when the system refused the thread.
static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();

/// The attempt this backend serves.
static ATTEMPTS: Attempts = Attempts::new();

/// The newest read per grant, so reads a newer one replaced do nothing on a stuck worker's
/// queue.
static READS: Reads = Reads::new();

thread_local! {
    /// The UI thread's follow of System Settings' window: its attempt, its thread's wakes and the
    /// workspace's notices, all let go when the attempt is retired.
    static FOLLOWING: RefCell<Option<Following>> = const { RefCell::new(None) };
}

struct Following {
    id: AttemptId,
    wake: mpsc::Sender<Wake>,
    _watch: settings_window::Watch,
}

/// What wakes a follow before its own clock: the front app as the workspace says it now, and
/// whether the screen may have changed under it; or Show System Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    Front { front: bool, fresh: bool },
    Show,
}

impl Grants for Mac {
    const GATED: &'static [Grant] = &[Grant::Keys];

    fn read(tell: impl Fn(GrantReport) + Clone + Send + 'static, grant: Grant, id: ReadId) {
        let report = tell.clone();
        let queued = READS.queued(grant, move || {
            report(GrantReport::Read(grant, id, read_now(grant)));
        });
        if !work(Box::new(queued)) {
            tell(GrantReport::Read(grant, id, None));
        }
    }

    fn ask(
        tell: impl Fn(GrantReport) + Clone + Send + 'static,
        id: AttemptId,
        grant: Grant,
        how: How,
    ) {
        ATTEMPTS.serve(id, grant);
        let report = tell.clone();
        let queued = work(Box::new(move || {
            let asked = carry_out(
                &ATTEMPTS,
                (id, grant, how),
                keys::listen_access,
                keys::request_listen,
                privacy::open_input_monitoring,
            );
            if let Some(asked) = asked {
                report(GrantReport::Asked(id, asked));
            }
        }));
        if !queued {
            tell(GrantReport::Asked(id, Err(Refused::Unopened)));
        }
    }

    fn follow(tell: impl Fn(GrantReport) + Clone + Send + 'static, id: AttemptId) {
        // The workspace's observers live on the main thread, so the follow starts and ends there,
        // in the order the pump asked.
        drop(run_on_main_thread(move || start_following(tell, id)));
    }

    fn show(id: AttemptId) {
        drop(run_on_main_thread(move || {
            FOLLOWING.with_borrow(|following| {
                if let Some(following) = following.as_ref().filter(|f| f.id == id) {
                    following.wake.send(Wake::Show).ok();
                }
            });
        }));
        if ATTEMPTS.want_reopen(id) != Some(Grant::Keys) {
            return;
        }
        work(Box::new(move || {
            reopen(&ATTEMPTS, id, privacy::open_input_monitoring);
        }));
    }

    fn retire(id: AttemptId) {
        ATTEMPTS.retire(id);
        drop(run_on_main_thread(move || {
            FOLLOWING.with_borrow_mut(|following| {
                if following.as_ref().is_some_and(|f| f.id == id) {
                    *following = None;
                }
            });
        }));
    }
}

/// Starts following for `id` on the main thread, in place of any follow before it; nothing when
/// the system refused the thread, and the row still has every control.
fn start_following(tell: impl Fn(GrantReport) + Send + 'static, id: AttemptId) {
    let (wake, wakes) = mpsc::channel();
    let heard = wake.clone();
    let watch = settings_window::watch(move |fresh| {
        let front = settings_window::in_front();
        heard.send(Wake::Front { front, fresh }).ok();
    });
    let started = std::thread::Builder::new()
        .name("grants-follow".into())
        .spawn(move || follow_window(id, &wakes, &tell));
    if started.is_err() {
        tracing::warn!("the permissions follow didn't start");
        return;
    }
    FOLLOWING.set(Some(Following {
        id,
        wake,
        _watch: watch,
    }));
}

/// Follows System Settings' window for attempt `id` until the window is gone or the follow is let
/// go, which closes `wakes`. Sleeps until the follow's next look or a wake.
fn follow_window(id: AttemptId, wakes: &mpsc::Receiver<Wake>, tell: &impl Fn(GrantReport)) {
    let mut follower = Follower::new(id, Instant::now());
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
        let reports = autoreleasepool(|_| {
            follower.turn(
                Instant::now(),
                woke,
                settings_window::windows,
                settings_window::window,
            )
        });
        for report in reports {
            let gone = report == GrantReport::Gone(id);
            tell(report);
            if gone {
                return;
            }
        }
    }
}

/// One attempt's follow, and whether System Settings was in front as last told.
struct Follower {
    id: AttemptId,
    follow: Follow,
    front: bool,
}

impl Follower {
    fn new(id: AttemptId, now: Instant) -> Self {
        Self {
            id,
            follow: Follow::new(now),
            // The link just brought System Settings forward.
            front: true,
        }
    }

    /// One wake, or the follow's own clock when there's none: what the pump is told.
    fn turn(
        &mut self,
        now: Instant,
        woke: Option<Wake>,
        windows: impl FnOnce() -> Option<Vec<Window>>,
        window: impl FnOnce(u32) -> Option<Window>,
    ) -> Vec<GrantReport> {
        let told = match woke {
            Some(Wake::Front { front, fresh }) => {
                let changed = std::mem::replace(&mut self.front, front) != front;
                match (front, fresh || changed) {
                    (_, false) => None,
                    (true, true) => self.follow.front(now),
                    (false, true) => self.follow.behind(now),
                }
            }
            Some(Wake::Show) => {
                self.follow.show(now);
                None
            }
            None => match self.follow.next() {
                Some((at, Look::Scan)) if at <= now => {
                    self.follow.scanned(now, windows().as_deref())
                }
                Some((at, Look::Window(id))) if at <= now => self.follow.looked(now, window(id)),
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

/// The newest read per grant: only it still matters, since the machine keeps one read in flight
/// per row, so an older queued read is replaced rather than run after a stuck worker recovers.
struct Reads([AtomicU64; GRANTS]);

/// The grants a read can be for, as the index [`Reads`] uses; add a grant here with its variant.
const GRANTS: usize = [Grant::Microphone, Grant::Keys, Grant::Screen].len();

impl Reads {
    const fn new() -> Self {
        Self([AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)])
    }

    /// Wraps `job` so it runs only while its read is the newest for its grant.
    fn queued(
        &'static self,
        grant: Grant,
        job: impl FnOnce() + Send + 'static,
    ) -> impl FnOnce() + Send + 'static {
        #[expect(
            clippy::as_conversions,
            reason = "a fieldless enum's variant index is its slot in `Reads`"
        )]
        let index = grant as usize;
        let ticket = self.0[index].fetch_add(1, Ordering::Relaxed) + 1;
        move || {
            if self.0[index].load(Ordering::Relaxed) == ticket {
                job();
            }
        }
    }
}

/// Queues `job` on the worker, which drains each job's Objective-C temporaries as it ends;
/// false when there's no worker to run it.
fn work(job: Job) -> bool {
    WORKER
        .get_or_init(|| {
            let (send, receive) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("grants".into())
                .spawn(move || {
                    for job in receive {
                        autoreleasepool(|_| job());
                    }
                })
                .inspect_err(|_| tracing::warn!("the permissions worker didn't start"))
                .ok()
                .map(|_| send)
        })
        .as_ref()
        .is_some_and(|send| send.send(job).is_ok())
}

/// `grant` as the system reads it now; none for a grant this backend doesn't gate.
fn read_now(grant: Grant) -> Option<Seen> {
    (grant == Grant::Keys).then(|| seen(keys::listen_access()))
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

/// Carries out one press for the attempt: reads the grant afresh, then claims the attempt just
/// before the system call. None when the attempt was retired first: nothing is asked or told.
fn carry_out(
    attempts: &Attempts,
    (id, grant, how): (AttemptId, Grant, How),
    read: impl FnOnce() -> ListenAccess,
    request: impl FnOnce(),
    open: impl FnOnce() -> bool,
) -> Option<Result<Route, Refused>> {
    if !attempts.claim(id) {
        return None;
    }
    if grant != Grant::Keys {
        return Some(Err(Refused::Unopened));
    }
    let listen = read();
    attempts
        .claim(id)
        .then(|| keys_route(how, listen, request, open))
}

/// Opens the attempt's link again, once for every Show pressed since the last reopen.
fn reopen(attempts: &Attempts, id: AttemptId, open: impl FnOnce() -> bool) {
    if attempts.take_reopen(id) && !open() {
        tracing::warn!("Input Monitoring's settings didn't open again");
    }
}

/// macOS's alert while it can still show it, for the main button or Ask macOS instead; else
/// Input Monitoring's list, where only the person can add or turn on Kumochi.
fn keys_route(
    how: How,
    listen: ListenAccess,
    request: impl FnOnce(),
    open: impl FnOnce() -> bool,
) -> Result<Route, Refused> {
    match how {
        How::Main | How::Request if listen.unanswered => {
            request();
            Ok(Route::Handed)
        }
        How::Request => Err(Refused::Spent),
        How::Main | How::Settings => {
            if open() {
                Ok(Route::Settings(Guide::List))
            } else {
                Err(Refused::Unopened)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use kumochi_shell_core::grants::place::Area;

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
        opens: fn() -> bool,
    ) -> (Result<Route, Refused>, bool, bool) {
        let (requested, opened) = (Cell::new(false), Cell::new(false));
        let route = keys_route(
            how,
            listen,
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
            route(How::Main, UNANSWERED, || true),
            (Ok(Route::Handed), true, false)
        );
        assert_eq!(route(How::Main, ANSWERED, || true), list);
        assert_eq!(route(How::Settings, UNANSWERED, || true), list);
    }

    /// Mutation: open the list for Ask macOS instead once macOS won't ask.
    #[test]
    fn ask_macos_instead_shows_the_alert_or_refuses_as_spent() {
        assert_eq!(
            route(How::Request, UNANSWERED, || true),
            (Ok(Route::Handed), true, false)
        );
        assert_eq!(
            route(How::Request, ANSWERED, || true),
            (Err(Refused::Spent), false, false)
        );
    }

    /// Mutation: report a link that didn't open as System Settings.
    #[test]
    fn a_link_that_did_not_open_is_refused() {
        assert_eq!(
            route(How::Settings, ANSWERED, || false),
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

    /// Which of the system's calls a press made: the read, the alert, the link.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Calls {
        read: bool,
        request: bool,
        open: bool,
    }

    fn carried(
        attempts: &Attempts,
        id: AttemptId,
        during_read: impl FnOnce(),
    ) -> (Option<Result<Route, Refused>>, Calls) {
        let calls = RefCell::new(Calls::default());
        let asked = carry_out(
            attempts,
            (id, Grant::Keys, How::Main),
            || {
                calls.borrow_mut().read = true;
                during_read();
                UNANSWERED
            },
            || calls.borrow_mut().request = true,
            || {
                calls.borrow_mut().open = true;
                true
            },
        );
        (asked, calls.into_inner())
    }

    /// Mutation: one ticket for every grant, so another grant's read replaces this one, or no
    /// guard, so stale reads drain before the current one.
    #[test]
    fn only_the_newest_queued_read_per_grant_runs() {
        use std::sync::atomic::AtomicUsize;
        let reads: &'static Reads = Box::leak(Box::new(Reads::new()));
        let ran: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
        let count = move || {
            ran.fetch_add(1, Ordering::Relaxed);
        };
        let first = reads.queued(Grant::Keys, count);
        let second = reads.queued(Grant::Keys, count);
        let other = reads.queued(Grant::Microphone, count);
        first();
        assert_eq!(
            ran.load(Ordering::Relaxed),
            0,
            "a replaced read does nothing"
        );
        second();
        other();
        assert_eq!(
            ran.load(Ordering::Relaxed),
            2,
            "the newest read of each grant runs"
        );
    }

    /// An attempt retired before its job runs, or while its job reads, reaches nothing and tells
    /// nothing. Mutations: drop either claim.
    #[test]
    fn a_retired_attempt_never_reaches_the_system() {
        let (id, _) = two_attempts();
        let attempts = Attempts::new();
        attempts.serve(id, Grant::Keys);
        attempts.retire(id);
        assert_eq!(carried(&attempts, id, || {}), (None, Calls::default()));
        attempts.serve(id, Grant::Keys);
        let read_only = Calls {
            read: true,
            ..Calls::default()
        };
        assert_eq!(
            carried(&attempts, id, || attempts.retire(id)),
            (None, read_only)
        );
        attempts.serve(id, Grant::Keys);
        let asked = Calls {
            read: true,
            request: true,
            open: false,
        };
        assert_eq!(
            carried(&attempts, id, || {}),
            (Some(Ok(Route::Handed)), asked)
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

    fn settings_window() -> Window {
        Window {
            id: 7,
            layer: 0,
            bounds: SETTINGS,
            on_screen: true,
        }
    }

    /// A follow found and shown at `start` plus 200 ms, with what it told on the way.
    fn followed(id: AttemptId, start: Instant) -> (Follower, Vec<GrantReport>) {
        let mut follower = Follower::new(id, start);
        let mut told = Vec::new();
        for after in [0, 50, 100, 150, 200] {
            told.extend(follower.turn(
                start + Duration::from_millis(after),
                None,
                || Some(vec![settings_window()]),
                |_| Some(settings_window()),
            ));
        }
        (follower, told)
    }

    /// The follow scans for the window, looks at it, tells where it is once it's still, and then
    /// that the grant is due a read. Mutations: tell nothing; never say a read is due.
    #[test]
    fn a_follow_tells_where_the_window_is_and_when_a_read_is_due() {
        let (id, _) = two_attempts();
        let (_, told) = followed(id, Instant::now());
        assert_eq!(
            told,
            [
                GrantReport::Anchor(id, Some(SETTINGS)),
                GrantReport::Due(id)
            ]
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
        let at = |after| start + Duration::from_millis(after);
        let mut wake = |after, front, fresh| {
            follower.turn(
                at(after),
                Some(Wake::Front { front, fresh }),
                || None,
                |_| None,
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
            moved.turn(
                at(300),
                Some(Wake::Front {
                    front: true,
                    fresh: true
                }),
                || None,
                |_| None
            ),
            [GrantReport::Anchor(id, None)],
            "a Space change looks afresh"
        );
    }
}
