//! One pair's private key frame: the receiver the core arms, and the opener admission minted.
//! The control reader takes the frame straight after its marker, before it decodes anything else.

use std::cell::RefCell;

use kumochi_protocol::key_submission::BODY_LEN;
use tokio::io::AsyncRead;

use super::Ended;
use super::connections::replacement::delivery::Receiver;

/// What opens this pair's private key frames, minted when the pair is admitted. No production
/// pair mints one yet, so every pair refuses a key check.
#[derive(Debug)]
pub(crate) enum KeyOpener {
    /// Opens nothing: the frame is already plain.
    #[cfg(test)]
    Plain,
    /// Fails every open.
    #[cfg(test)]
    Refusing,
}

/// The pair's opener failed; the pair ends.
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no production opener exists yet")
    )]
    #[error("the key frame didn't open")]
    Refused,
}

impl KeyOpener {
    fn open(&self, body: &mut [u8; BODY_LEN]) -> Result<(), OpenError> {
        let _ = body;
        match *self {
            #[cfg(test)]
            Self::Plain => Ok(()),
            #[cfg(test)]
            Self::Refusing => Err(OpenError::Refused),
        }
    }
}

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
        let id = receiver.id();
        if id.request != request {
            return Err(Ended::Broken("unexpected key submission"));
        }
        receiver
            .receive(id, pipe, |body| self.opener.open(body))
            .await
    }
}
