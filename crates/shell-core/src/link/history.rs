//! Bounded history reads share the outbox's erase fence without waiting on its owner.

use std::sync::TryLockError;

use kumochi_protocol::message::DataToBrain;

use super::{DataOut, LinkHandle, Session};
use crate::threads::Threads;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSend {
    Queued,
    /// No request slots were claimed; retry the current history, not a saved batch.
    Busy,
    /// The pair or its queue can no longer service these reads.
    Refused,
}

impl LinkHandle {
    pub fn try_send_pages(&self, session: &Session, threads: &mut Threads) -> PageSend {
        if !session.open() {
            return PageSend::Refused;
        }
        let outbox = match self.shared.outbox.try_lock() {
            Ok(outbox) => outbox,
            Err(TryLockError::WouldBlock) => return PageSend::Busy,
            Err(TryLockError::Poisoned(_)) => return PageSend::Refused,
        };
        if !session.open() || self.shared.erase_fenced(session.generation) {
            return PageSend::Refused;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.recording {
            return queue(threads, |message| recording.try_send(message).is_ok());
        }
        let Some(outbox) = outbox
            .as_ref()
            .filter(|outbox| outbox.generation == session.generation && !outbox.pipe.is_aborted())
        else {
            return PageSend::Refused;
        };
        queue(threads, |message| {
            outbox.data.try_send(DataOut::Submit(message)).is_ok()
        })
    }
}

fn queue(threads: &mut Threads, send: impl FnMut(DataToBrain) -> bool) -> PageSend {
    if threads.cards_broken() {
        return PageSend::Refused;
    }
    let requests = threads.pump_requests();
    if threads.exhausted() || !requests.into_iter().all(send) {
        PageSend::Refused
    } else {
        PageSend::Queued
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{
        ActionState, DataToShell, DraftId, EventId, Incarnation, PageEvent, PageEventKind,
        StateVersion, ThreadId,
    };

    use super::*;

    #[test]
    fn broken_cards_end_the_pair() {
        let (link, sent) = LinkHandle::recording();
        let pair = Session::detached(1, Incarnation(1));
        let (_, mut chat) = Threads::bounded_pair();
        chat.connected();
        chat.show_for(Some(ThreadId(3)));
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Queued);
        chat.apply_for_tests(DataToShell::Page {
            request: 1,
            thread: ThreadId(3),
            events: vec![PageEvent {
                id: EventId(4),
                created_ms: 0,
                run: None,
                kind: PageEventKind::Issue { draft: DraftId(9) },
                text: "title".into(),
                cut: false,
                written: false,
            }],
            next: None,
        });
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Queued);
        assert_eq!(std::iter::from_fn(|| sent.try_recv().ok()).count(), 2);
        for state in [ActionState::Draft, ActionState::Sending] {
            chat.action_state(DraftId(9), StateVersion(4), state, None, None);
        }
        assert!(chat.cards_broken(), "two states at one version conflict");
        chat.events_changed(ThreadId(3));
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Refused);
        assert!(!chat.owns_request(3), "a broken history claims no read");
        assert!(sent.try_recv().is_err(), "and sends none");
    }
}
