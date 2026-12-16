use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::Poll;

use kumochi_protocol::Secret;
use kumochi_protocol::key_submission::BODY_LEN;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::time::Instant;
use zeroize::Zeroizing;

use super::{
    Accounts, Attempt, Candidate, Failure, Fence, Outcome, Replacement, SecretBytes, State, Step,
};
use crate::runtime::Ended;
use crate::runtime::key_intercept::OpenError;

#[derive(Default)]
enum Frame {
    #[default]
    Empty,
    Receiving,
    Complete(SecretBytes),
    Spent,
}

#[derive(Default)]
pub(super) struct Inbox(Arc<Mutex<Frame>>);

pub(in crate::runtime) struct Receiver {
    id: Attempt,
    by: Instant,
    fence: Fence,
    old: Option<Fence>,
    inbox: Weak<Mutex<Frame>>,
}

struct Revoke<'a>(Option<&'a Fence>);

impl Drop for Revoke<'_> {
    fn drop(&mut self) {
        if let Some(fence) = self.0.take() {
            fence.revoke();
        }
    }
}

impl Replacement {
    pub(super) fn ready(&self, id: Attempt) -> Option<(&Candidate, &Inbox)> {
        let State::Pending(p) = &self.slot.as_ref()?.state else {
            return None;
        };
        let Step::Ready(_, inbox) = &p.step else {
            return None;
        };
        (self.epoch == Some(id.epoch) && p.id == id).then_some((p, inbox))
    }

    pub(in crate::runtime) fn receiver(&self, id: Attempt) -> Option<Receiver> {
        let (p, inbox) = self.ready(id)?;
        p.live().then(|| Receiver {
            id,
            by: p.by,
            fence: p.fence.clone(),
            old: p.old.clone(),
            inbox: Arc::downgrade(&inbox.0),
        })
    }
}

impl Receiver {
    pub(in crate::runtime) fn id(&self) -> Attempt {
        self.id
    }

    fn live(&self) -> Result<(), Ended> {
        if Instant::now() >= self.by
            || !self.fence.open()
            || self.old.as_ref().is_some_and(|f| !f.open())
        {
            return Err(Ended::Lost);
        }
        Ok(())
    }

    async fn fill(
        &self,
        input: &mut (impl AsyncRead + Unpin),
        buf: &mut [u8],
    ) -> Result<(), Ended> {
        let mut filled = 0;
        while filled < buf.len() {
            let read = poll_fn(|cx| {
                self.live()?;
                let mut rest = ReadBuf::new(&mut buf[filled..]);
                match Pin::new(&mut *input).poll_read(cx, &mut rest) {
                    Poll::Ready(Ok(())) => Poll::Ready(Ok(rest.filled().len())),
                    Poll::Ready(Err(_)) => Poll::Ready(Err(Ended::Lost)),
                    Poll::Pending => Poll::Pending,
                }
            })
            .await?;
            if read == 0 {
                return Err(Ended::Lost);
            }
            filled += read;
        }
        Ok(())
    }

    pub(in crate::runtime) async fn receive(
        &mut self,
        id: Attempt,
        input: &mut (impl AsyncRead + Unpin),
        open: impl FnOnce(&mut [u8; BODY_LEN]) -> Result<(), OpenError>,
    ) -> Result<(), Ended> {
        let mut revoke = Revoke(Some(&self.fence));
        self.live()?;
        {
            let inbox = self.inbox.upgrade().ok_or(Ended::Lost)?;
            let mut frame = inbox.try_lock().map_err(|_| Ended::Lost)?;
            if id != self.id || !matches!(*frame, Frame::Empty) {
                return Err(Ended::Broken("unexpected key delivery"));
            }
            *frame = Frame::Receiving;
        }
        let read = async {
            let mut len = [0; 4];
            self.fill(input, &mut len).await?;
            if usize::try_from(u32::from_le_bytes(len)) != Ok(BODY_LEN) {
                return Err(Ended::Broken("invalid key frame size"));
            }
            let mut bytes = Zeroizing::new(vec![0; BODY_LEN]);
            self.fill(input, &mut bytes).await?;
            Ok(bytes)
        };
        let waiting = self
            .fence
            .while_open(tokio::time::timeout_at(self.by, read));
        let mut bytes = match &self.old {
            Some(old) => old.while_open(waiting).await.ok_or(Ended::Lost)?,
            None => waiting.await,
        }
        .ok_or(Ended::Lost)?
        .map_err(|_| Ended::Lost)??;
        self.live()?;
        open(bytes.as_mut_slice().try_into().map_err(|_| Ended::Lost)?).map_err(|_| Ended::Lost)?;
        self.live()?;
        let inbox = self.inbox.upgrade().ok_or(Ended::Lost)?;
        *inbox.try_lock().map_err(|_| Ended::Lost)? = Frame::Complete(Secret::new(bytes));
        revoke.0 = None;
        Ok(())
    }
}

impl Accounts {
    /// Checks the frame `receive` completed for `id`; only `receive` makes one complete.
    pub(in crate::runtime) fn consume_key(&mut self, id: Attempt) -> Result<(), Outcome> {
        let stale = Outcome::Failed(Failure::Changed);
        let Some((_, inbox)) = self.connections.replacement.ready(id) else {
            return Err(stale);
        };
        let body = {
            let Ok(mut frame) = inbox.0.try_lock() else {
                return Err(stale);
            };
            let Frame::Complete(body) = std::mem::replace(&mut *frame, Frame::Spent) else {
                return Err(stale);
            };
            body
        };
        self.deliver_key(id, body).map_err(|outcome| {
            self.connections.replacement.interrupt();
            match outcome {
                Outcome::Failed(Failure::Changed) => Outcome::Unverified,
                outcome => outcome,
            }
        })
    }
}
