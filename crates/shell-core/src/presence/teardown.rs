use kumochi_protocol::message::{ControlToBrain, GestureId};

use crate::custody::Enqueued;
use crate::link::{InputCancel, LinkHandle, Session};
use crate::runs::Runs;

/// Revokes tracked input and returns its cancel only if the original outbox accepted it.
pub fn cancel_tracked_input(link: &LinkHandle) -> Option<InputCancel> {
    link.revoke_input_cancel()
        .filter(|cancel| link.dispatch_input_cancel(cancel))
}

/// Consumes the Runs cancel, sending it unless any of `covered`, cancels other owners send, is
/// the same cancel.
pub fn drain_hold_cancel<'a>(
    link: &LinkHandle,
    session: Option<&Session>,
    runs: &mut Runs,
    covered: impl IntoIterator<Item = &'a InputCancel>,
) -> bool {
    enqueue_hold_cancel(link, session, runs, covered) != Enqueued::Failed
}

/// [`drain_hold_cancel`], saying what became of the cancel: none owed, or another owner's, is
/// `Covered`.
pub fn enqueue_hold_cancel<'a>(
    link: &LinkHandle,
    session: Option<&Session>,
    runs: &mut Runs,
    covered: impl IntoIterator<Item = &'a InputCancel>,
) -> Enqueued {
    send_hold_cancel(link, session, runs.take_hold_cancel(), covered)
}

/// [`enqueue_hold_cancel`] of `gesture`'s debt alone: another hold's stays owed.
pub fn enqueue_hold_cancel_of<'a>(
    link: &LinkHandle,
    session: Option<&Session>,
    runs: &mut Runs,
    gesture: GestureId,
    covered: impl IntoIterator<Item = &'a InputCancel>,
) -> Enqueued {
    send_hold_cancel(link, session, runs.take_hold_cancel_of(gesture), covered)
}

fn send_hold_cancel<'a>(
    link: &LinkHandle,
    session: Option<&Session>,
    owed: Option<ControlToBrain>,
    covered: impl IntoIterator<Item = &'a InputCancel>,
) -> Enqueued {
    let Some(message) = owed else {
        return Enqueued::Covered;
    };
    let Some(session) = session else {
        return Enqueued::Failed;
    };
    if matches!(message, ControlToBrain::GestureCancel { gesture }
        if covered.into_iter().any(|cancel| cancel.target() == (gesture, session.generation())))
    {
        Enqueued::Covered
    } else if link.send_control(session, message) {
        Enqueued::Accepted
    } else {
        Enqueued::Failed
    }
}

/// Clears a dropped presence's pending input and ends its connection, even if a send fails.
pub fn end_link(link: &LinkHandle, session: Option<&Session>, runs: &mut Runs) {
    let queued = cancel_tracked_input(link);
    runs.cancel_hold();
    let _queued = drain_hold_cancel(link, session, runs, queued.as_ref());
    if let Some(session) = session {
        link.end(session);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use async_channel::{Receiver, TryRecvError};
    use kumochi_protocol::message::{GestureId, Incarnation, ThreadId, ThreadOp};

    use super::*;
    use crate::platform::microphone::MicError;

    const HOLD: GestureId = GestureId(7);

    fn recognized_hold() -> (LinkHandle, Session, Runs, Receiver<ControlToBrain>) {
        let (mut link, _data) = LinkHandle::recording();
        let controls = link.record_controls();
        let session = Session::detached(1, Incarnation(1));
        let mut runs = Runs::default();
        runs.met(Incarnation(1));
        runs.connected(session.generation());
        runs.settings(ThreadId(1));
        let offer = runs
            .begin_screen_hold(HOLD, 0, crate::runs::ScreenTarget::Unsettled, None)
            .unwrap();
        assert!(link.send_control(&session, offer.clone()));
        assert_eq!(controls.try_recv(), Ok(offer));
        (link, session, runs, controls)
    }

    #[test]
    fn explicit_cancel_queues_once_and_keeps_the_connection_open() {
        let (link, session, mut runs, controls) = recognized_hold();
        let token = link.microphone_gate().arm(HOLD).unwrap();
        link.track_input(HOLD);

        let queued = cancel_tracked_input(&link);
        assert!(!link.input_is(HOLD));
        assert_eq!(
            token.mode(&AtomicBool::new(true), Instant::now()),
            Err(MicError::Cancelled)
        );
        runs.cancel_hold();
        assert!(drain_hold_cancel(
            &link,
            Some(&session),
            &mut runs,
            queued.as_ref()
        ));
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(runs.take_hold_cancel(), None);
        assert!(session.open());
    }

    #[test]
    fn a_deferred_cancel_owns_the_wire_before_and_after_dispatch() {
        for dispatch_first in [false, true] {
            let (link, session, mut runs, controls) = recognized_hold();
            let generation = session.generation();
            link.track_input(HOLD);
            link.watch_revoke(HOLD, generation);

            let raw = link.revoke_input_for_dispatch().unwrap();
            if dispatch_first {
                assert!(link.dispatch_input_cancel(&raw));
            }
            runs.cancel_hold();
            let deferred = link.deferred_input_cancel(HOLD, generation);
            assert!(drain_hold_cancel(
                &link,
                Some(&session),
                &mut runs,
                deferred.as_ref()
            ));
            if !dispatch_first {
                assert!(link.dispatch_input_cancel(&raw));
            }

            assert_eq!(
                controls.try_recv(),
                Ok(ControlToBrain::GestureCancel { gesture: HOLD })
            );
            assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
            assert_eq!(runs.take_hold_cancel(), None);
            assert!(session.open());
            assert!(link.was_revoked(HOLD));
            assert_eq!(
                link.deferred_input_cancel(HOLD, generation + 1)
                    .map(|cancel| cancel.target()),
                None
            );
            assert_eq!(
                link.deferred_input_cancel(GestureId(8), generation)
                    .map(|cancel| cancel.target()),
                None
            );
        }
    }

    /// A press owns hold A's deferred cancel while a later explicit cancel queues tracked hold
    /// B's: either covers the Runs cancel it matches, so the brain hears each once.
    #[test]
    fn either_owned_cancel_covers_the_runs_cancel_it_matches() {
        let (link, session, mut runs, controls) = recognized_hold();
        let generation = session.generation();
        link.track_input(HOLD);
        link.watch_revoke(HOLD, generation);
        let pressed = link.revoke_input_for_dispatch().unwrap();
        assert!(link.dispatch_input_cancel(&pressed));
        let later = GestureId(8);
        link.track_input(later);
        let queued = cancel_tracked_input(&link);
        assert_eq!(
            queued.as_ref().map(InputCancel::target),
            Some((later, generation))
        );

        runs.cancel_hold();
        let deferred = link.deferred_input_cancel(HOLD, generation);
        assert!(drain_hold_cancel(
            &link,
            Some(&session),
            &mut runs,
            queued.iter().chain(&deferred)
        ));

        for gesture in [HOLD, later] {
            assert_eq!(
                controls.try_recv(),
                Ok(ControlToBrain::GestureCancel { gesture })
            );
        }
        assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(runs.take_hold_cancel(), None);
    }

    fn set_model() -> ControlToBrain {
        ControlToBrain::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: ThreadId(1),
            choice: None,
        })
    }

    /// A model change that revoked the watched hold and queued its cancel covers the hold's later
    /// Runs cancel: the brain hears it once, and the enqueue still counts as accepted, so an
    /// adopted run's speaker follows. A local revoke, or a change watched on another pair, covers
    /// nothing. Mutations: don't mark the mutation's cancel; mark a local revoke too.
    #[test]
    fn a_model_changes_queued_cancel_covers_only_its_own_hold_on_its_pair() {
        #[derive(Clone, Copy, Debug)]
        enum Before {
            ModelChange,
            LocalRevoke,
            WatchedOnAnotherPair,
        }
        for before in [
            Before::ModelChange,
            Before::LocalRevoke,
            Before::WatchedOnAnotherPair,
        ] {
            let (link, session, mut runs, controls) = recognized_hold();
            let generation = session.generation();
            link.track_input(HOLD);
            let watched = match before {
                Before::WatchedOnAnotherPair => generation + 1,
                _ => generation,
            };
            link.watch_revoke(HOLD, watched);
            let mut told = Vec::new();
            if let Before::LocalRevoke = before {
                assert!(link.revoke_input_of(HOLD));
            } else {
                assert!(link.send_control(&session, set_model()));
                told.extend(std::iter::from_fn(|| controls.try_recv().ok()));
                assert_eq!(
                    told,
                    [ControlToBrain::GestureCancel { gesture: HOLD }, set_model()]
                );
            }
            assert!(link.was_revoked(HOLD), "{before:?}");

            runs.cancel_hold();
            let enqueued = enqueue_hold_cancel(&link, Some(&session), &mut runs, None);
            told.extend(std::iter::from_fn(|| controls.try_recv().ok()));
            let cancels = (told.iter())
                .filter(|sent| **sent == ControlToBrain::GestureCancel { gesture: HOLD })
                .count();
            let expected = match before {
                Before::ModelChange | Before::LocalRevoke => 1,
                Before::WatchedOnAnotherPair => 2,
            };
            assert_eq!(cancels, expected, "{before:?}");
            assert_eq!(enqueued, Enqueued::Accepted, "{before:?}");
            assert!(session.open(), "{before:?}");
        }
    }

    /// The cancel a model change queued for one hold never covers another hold's.
    #[test]
    fn a_model_changes_cancel_covers_no_other_hold() {
        let (link, session, mut runs, controls) = recognized_hold();
        let other = GestureId(8);
        link.track_input(other);
        link.watch_revoke(other, session.generation());
        assert!(link.send_control(&session, set_model()));
        let told: Vec<_> = std::iter::from_fn(|| controls.try_recv().ok()).collect();
        assert_eq!(
            told,
            [
                ControlToBrain::GestureCancel { gesture: other },
                set_model()
            ]
        );

        runs.cancel_hold();
        let enqueued = enqueue_hold_cancel(&link, Some(&session), &mut runs, None);
        assert_eq!(enqueued, Enqueued::Accepted);
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
    }

    /// The cancel a model change queued on one pair covers nothing on the next.
    #[test]
    fn a_model_changes_cancel_covers_nothing_on_the_next_pair() {
        let (link, session, _runs, controls) = recognized_hold();
        link.track_input(HOLD);
        link.watch_revoke(HOLD, session.generation());
        assert!(link.send_control(&session, set_model()));
        let cancel = ControlToBrain::GestureCancel { gesture: HOLD };
        let told: Vec<_> = std::iter::from_fn(|| controls.try_recv().ok()).collect();
        assert_eq!(told, [cancel.clone(), set_model()]);

        let next = Session::detached(session.generation() + 1, Incarnation(1));
        assert!(link.send_control(&next, cancel.clone()));
        assert_eq!(controls.try_recv(), Ok(cancel));
    }

    #[test]
    fn explicit_cancel_drains_runs_if_the_first_enqueue_was_refused() {
        let (mut link, session, mut runs, _) = recognized_hold();
        let controls = link.record_controls_bounded();
        let filler = ControlToBrain::GestureCancel {
            gesture: GestureId(9),
        };
        for _ in 0..controls.capacity().unwrap() {
            assert!(link.send_control(&session, filler.clone()));
        }
        link.track_input(HOLD);

        let queued = cancel_tracked_input(&link);
        assert!(!link.input_is(HOLD));
        while let Ok(message) = controls.try_recv() {
            assert_eq!(message, filler);
        }
        runs.cancel_hold();
        assert!(drain_hold_cancel(
            &link,
            Some(&session),
            &mut runs,
            queued.as_ref()
        ));
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_cancel_queued_on_another_generation_does_not_hide_the_runs_cancel() {
        let (link, _, _, controls) = recognized_hold();
        let session = Session::detached(2, Incarnation(2));
        let mut runs = Runs::default();
        runs.met(Incarnation(2));
        runs.connected(session.generation());
        runs.settings(ThreadId(1));
        runs.begin_screen_hold(HOLD, 0, crate::runs::ScreenTarget::Unsettled, None)
            .unwrap();
        link.track_input(HOLD);

        let queued = cancel_tracked_input(&link);
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        runs.cancel_hold();
        assert!(drain_hold_cancel(
            &link,
            Some(&session),
            &mut runs,
            queued.as_ref()
        ));
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_tracked_pending_hold_is_cancelled_once_when_presence_drops() {
        let (link, session, mut runs, controls) = recognized_hold();
        let token = link.microphone_gate().arm(HOLD).unwrap();
        link.track_input(HOLD);

        end_link(&link, Some(&session), &mut runs);
        end_link(&link, Some(&session), &mut runs);
        assert!(!session.open());
        assert!(!link.input_is(HOLD));
        assert_eq!(
            token.mode(&AtomicBool::new(true), Instant::now()),
            Err(MicError::Cancelled)
        );
        assert_eq!(runs.take_hold_cancel(), None);
        drop(link);
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn a_distinct_runs_cancel_already_queued_is_not_lost_on_drop() {
        let (link, session, mut runs, controls) = recognized_hold();
        let tracked = GestureId(9);
        runs.cancel_hold();
        link.track_input(tracked);

        end_link(&link, Some(&session), &mut runs);
        drop(link);
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: tracked })
        );
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn a_refused_cancel_does_not_leave_local_input_or_the_connection_open() {
        let (link, session, mut runs, controls) = recognized_hold();
        let token = link.microphone_gate().arm(HOLD).unwrap();
        link.track_input(HOLD);
        controls.close();

        end_link(&link, Some(&session), &mut runs);
        assert!(!session.open());
        assert!(!link.input_is(HOLD));
        assert_eq!(
            token.mode(&AtomicBool::new(true), Instant::now()),
            Err(MicError::Cancelled)
        );
        assert_eq!(runs.take_hold_cancel(), None);
        assert_eq!(controls.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn a_stale_input_claim_does_not_suppress_the_current_runs_cancel() {
        let (link, session, mut runs, controls) = recognized_hold();
        link.track_input_on(HOLD, 0);

        end_link(&link, Some(&session), &mut runs);
        drop(link);
        assert_eq!(
            controls.try_recv(),
            Ok(ControlToBrain::GestureCancel { gesture: HOLD })
        );
        assert_eq!(controls.try_recv(), Err(TryRecvError::Closed));
    }
}
