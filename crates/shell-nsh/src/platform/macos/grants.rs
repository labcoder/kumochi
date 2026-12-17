//! The Mac's permissions: Input Monitoring, read and asked for on one worker thread, so a hung
//! system call holds that thread and never multiplies them. The fixed link is opened here; Chat's
//! link allowlist isn't widened. How it fits: docs/development/permissions.md.

use std::sync::mpsc;
use std::sync::{Mutex, OnceLock, PoisonError};

use kumochi_shell_core::grants::{
    Access, AttemptId, Grant, Guide, How, Offer, ReadId, Refused, Route, Seen,
};
use kumochi_shell_core::platform::macos::keys::{self, ListenAccess};
use kumochi_shell_core::platform::macos::privacy;

use super::Mac;
use crate::platform::{GrantReport, Grants};

type Job = Box<dyn FnOnce() + Send>;

/// The one worker, started on first use; none when the system refused the thread.
static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();

/// The attempt the backend serves until it's released: a queued ask or link for any other id is
/// dropped before it reaches the system.
static LIVE: Mutex<Option<(AttemptId, Grant)>> = Mutex::new(None);

impl Grants for Mac {
    const GATED: &'static [Grant] = &[Grant::Keys];

    fn read(tell: impl Fn(GrantReport) + Clone + Send + 'static, grant: Grant, id: ReadId) {
        let report = tell.clone();
        if !work(Box::new(move || {
            report(GrantReport::Read(grant, id, read_now(grant)));
        })) {
            tell(GrantReport::Read(grant, id, None));
        }
    }

    fn ask(
        tell: impl Fn(GrantReport) + Clone + Send + 'static,
        id: AttemptId,
        grant: Grant,
        how: How,
    ) {
        *live() = Some((id, grant));
        let report = tell.clone();
        let queued = work(Box::new(move || {
            if is_live(id) {
                report(GrantReport::Asked(id, carry_out(grant, how)));
            }
        }));
        if !queued {
            tell(GrantReport::Asked(id, Err(Refused::Unopened)));
        }
    }

    fn show(id: AttemptId) {
        let Some((_, grant)) = *live() else {
            return;
        };
        let queued = work(Box::new(move || {
            if is_live(id) && grant == Grant::Keys && !privacy::open_input_monitoring() {
                tracing::warn!("Input Monitoring's settings didn't open again");
            }
        }));
        if !queued {
            tracing::warn!("the permissions worker isn't running");
        }
    }

    fn release(id: AttemptId) {
        let mut live = live();
        if live.is_some_and(|(open, _)| open == id) {
            *live = None;
        }
    }
}

fn live() -> std::sync::MutexGuard<'static, Option<(AttemptId, Grant)>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_live(id: AttemptId) -> bool {
    live().is_some_and(|(open, _)| open == id)
}

/// Queues `job` on the worker; false when there's no worker to run it.
fn work(job: Job) -> bool {
    WORKER
        .get_or_init(|| {
            let (send, receive) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("grants".into())
                .spawn(move || receive.into_iter().for_each(|job| job()))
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

/// Carries out one press on `grant`, reading it afresh first.
pub(super) fn carry_out(grant: Grant, how: How) -> Result<Route, Refused> {
    if grant != Grant::Keys {
        return Err(Refused::Unopened);
    }
    keys_route(
        how,
        keys::listen_access(),
        keys::request_listen,
        privacy::open_input_monitoring,
    )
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
    use std::cell::Cell;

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
}
