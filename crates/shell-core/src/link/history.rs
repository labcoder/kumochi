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

fn queue(threads: &mut Threads, send: impl FnOnce(DataToBrain) -> bool) -> PageSend {
    let request = threads.main_history_request();
    if threads.exhausted() || !request.is_none_or(send) {
        PageSend::Refused
    } else {
        PageSend::Queued
    }
}
