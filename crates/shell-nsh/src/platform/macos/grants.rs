//! The Mac's permissions: Input Monitoring, read and asked for on one worker thread, so a hung
//! system call holds that thread and never multiplies them. The fixed link is opened here; Chat's
//! link allowlist isn't widened. How it fits: docs/development/permissions.md.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use kumochi_shell_core::grants::{
    Access, AttemptId, Grant, Guide, How, Offer, ReadId, Refused, Route, Seen,
};
use kumochi_shell_core::platform::macos::keys::{self, ListenAccess};
use kumochi_shell_core::platform::macos::privacy;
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

    fn show(id: AttemptId) {
        if ATTEMPTS.want_reopen(id) != Some(Grant::Keys) {
            return;
        }
        work(Box::new(move || {
            reopen(&ATTEMPTS, id, privacy::open_input_monitoring);
        }));
    }

    fn retire(id: AttemptId) {
        ATTEMPTS.retire(id);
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
}
