use std::sync::PoisonError;
use std::time::Instant;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{ConnectionOp, ControlToBrain};

use super::{LinkHandle, PipeClient, QueuedInput, Session, Shared};
use crate::connections::Lent;

#[derive(Debug)]
pub(super) struct Pending {
    request: u64,
    by: Instant,
    frame: Lent,
}

impl Pending {
    fn queue(self, input: &mut QueuedInput, out: &async_channel::Sender<ControlToBrain>) -> bool {
        if input.key.is_some() || Instant::now() >= self.by {
            return false;
        }
        let request = self.request;
        input.key = Some(self);
        let marker = ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request });
        if out.try_send(marker).is_err() {
            input.key = None;
            return false;
        }
        true
    }

    fn write(
        self,
        request: u64,
        marker: &ControlToBrain,
        mut send: impl FnMut(&[u8], Instant) -> std::io::Result<usize>,
    ) -> bool {
        let Ok(marker) = frame::encode(marker, Pipe::Control) else {
            return false;
        };
        let mut write = |bytes: &[u8]| {
            Instant::now() < self.by && send(bytes, self.by).is_ok_and(|n| n == bytes.len())
        };
        request == self.request
            && write(&marker)
            && write(self.frame.bytes())
            && Instant::now() < self.by
    }
}

impl LinkHandle {
    pub(crate) fn key_open(&self, session: &Session) -> bool {
        let same = session
            .io
            .link
            .ptr_eq(&std::sync::Arc::downgrade(&self.shared));
        #[cfg(any(test, feature = "test-support"))]
        let same = same || self.control_recording.is_some();
        same && session.open()
            && !self.is_quitting()
            && !self.shared.erase_fenced(session.generation)
    }

    pub(crate) fn queue_key(
        &self,
        session: &Session,
        request: u64,
        by: Instant,
        frame: Lent,
    ) -> bool {
        let pending = Pending { request, by, frame };
        #[cfg(any(test, feature = "test-support"))]
        if let Some(out) = &self.control_recording {
            return self.key_open(session) && pending.queue(&mut QueuedInput::default(), out);
        }
        self.shared.outbox(session, |out| {
            self.key_open(session) && pending.queue(&mut out.queued_input, &out.control)
        }) == Some(true)
    }
}

impl Shared {
    pub(super) fn write_key(
        &self,
        pipe: &PipeClient,
        request: u64,
        marker: &ControlToBrain,
    ) -> bool {
        let pending = self
            .outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .filter(|out| std::ptr::eq(pipe, out.pipe.as_ref()))
            .and_then(|out| out.queued_input.key.take());
        pending.is_some_and(|key| {
            key.write(request, marker, |bytes, by| pipe.write_by(bytes, Some(by)))
        })
    }
}

#[cfg(test)]
mod tests;
