//! One drawing sample per connection attempt, started before launch and settled before the greeting.

use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::TextMetricsV1;

use super::{LinkEvent, Shared};

/// Only the numeric profile goes over the pipe.
#[derive(Clone, Default)]
pub struct DrawingText {
    pub profile: Option<TextMetricsV1>,
    pub font_family: Option<Arc<str>>,
}

/// The host's snapshot and, while measuring, a single answer and its deadline.
#[derive(Default)]
pub struct TextSample {
    pub snapshot: DrawingText,
    pub pending: Option<(Receiver<TextMetricsV1>, Instant)>,
}

pub(crate) struct TextWait<'a> {
    pub(crate) sample: TextSample,
    shared: &'a Shared,
    events: &'a Sender<LinkEvent>,
}

impl<'a> TextWait<'a> {
    pub(super) fn start(
        sample: impl FnOnce(Instant) -> TextSample,
        by: Instant,
        shared: &'a Shared,
        events: &'a Sender<LinkEvent>,
    ) -> Option<Self> {
        if events.is_closed() {
            return None;
        }
        let mut sample = sample(by);
        if let Some((_, deadline)) = &mut sample.pending {
            *deadline = (*deadline).min(by);
        }
        Some(Self {
            sample,
            shared,
            events,
        })
    }

    pub(crate) fn settle(self) -> Option<DrawingText> {
        self.wait(thread::park_timeout)
    }

    pub(super) fn wait(self, mut park: impl FnMut(Duration)) -> Option<DrawingText> {
        let TextSample {
            mut snapshot,
            pending,
        } = self.sample;
        let Some((answer, by)) = pending else {
            return (!self.events.is_closed()).then_some(snapshot);
        };
        let link = self.shared.profile_wait.get_or_init(thread::current);
        let waker = Waker::from(Arc::new(WakeLink(link.clone())));
        let mut cx = Context::from_waker(&waker);
        let mut closed = pin!(self.events.closed());
        let mut answer = pin!(answer.recv());
        loop {
            if closed.as_mut().poll(&mut cx).is_ready() {
                return None;
            }
            if self.shared.quitting() {
                break;
            }
            if let Poll::Ready(profile) = answer.as_mut().poll(&mut cx) {
                snapshot.profile = profile.ok();
                break;
            }
            let left = by.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            park(left);
        }
        Some(snapshot)
    }
}

struct WakeLink(thread::Thread);

impl Wake for WakeLink {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
