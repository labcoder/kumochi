//! One pair's private key frame: the receiver the core arms, and the opener admission minted.
//! The control reader takes the frame straight after its marker, before it decodes anything else.

use std::cell::RefCell;

use tokio::io::AsyncRead;

use super::Ended;
use super::connections::replacement::delivery::Receiver;
pub(crate) use crate::platform::key_opener::{KeyOpener, OpenError};

/// The pair's armed receiver and opener, shared by the core (which arms) and the reader.
pub(super) struct Intercept {
    armed: RefCell<Option<Receiver>>,
    opener: KeyOpener,
}

impl Intercept {
    pub(super) fn new(opener: KeyOpener) -> Self {
        Self {
            armed: RefCell::new(None),
            opener,
        }
    }

    /// Arms the next frame; called before the attempt's `ReadyToSubmit` is queued.
    pub(super) fn arm(&self, receiver: Receiver) {
        *self.armed.borrow_mut() = Some(receiver);
    }

    /// Reads the frame the marker for `request` announced. Anything but the armed attempt's
    /// frame ends the pair: the bytes that follow can't be skipped.
    pub(super) async fn receive(
        &self,
        request: u64,
        pipe: &mut (impl AsyncRead + Unpin),
    ) -> Result<(), Ended> {
        let taken = self.armed.borrow_mut().take();
        let mut receiver = taken.ok_or(Ended::Broken("unexpected key submission"))?;
        if receiver.id().request != request {
            return Err(Ended::Broken("unexpected key submission"));
        }
        receiver.receive(pipe, |body| self.opener.open(body)).await
    }
}
