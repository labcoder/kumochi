//! The hold's microphone source: what its events decide, and the packet forwarder. The host
//! starts the microphone, runs the timers and spawns [`forward`] (voice.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_channel::Receiver;
use kumochi_protocol::message::{DataToBrain, GestureId, MicPcm};
use zeroize::Zeroize as _;

use super::level::VoiceLevel;
use super::owner::{Ctx, Owner, Steps};
use super::{FailureReason, FailureStage, ReceiptStep, Stamp};
use crate::link::output::Denied;
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::{CollectionGate, Finalization, Generation, MicError};
use crate::strings::Text;

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;

/// What the admitted hold's microphone source reports, in its own order.
#[derive(Clone, Copy)]
pub enum SourceEvent<'a> {
    /// The reserved start failed, or the microphone records.
    Started(Result<(), MicError>),
    /// Five seconds before `watch`'s limit.
    NearLimit {
        watch: &'a Generation,
        alive: &'a AtomicBool,
        stamp: Stamp,
    },
    /// `watch` stopped preparing or collecting, and its drain passed.
    Unavailable(&'a Generation),
    /// The running receipt was refused, and the microphone stopped.
    Refused(GestureId),
    /// The physical receipt, after `count` forwarded packets.
    Receipt {
        gesture: GestureId,
        receipt: Result<Finalization, MicError>,
        count: u32,
    },
}

/// Where a hold's packets go while its input, connection and choice hold.
pub struct Forward {
    pub link: LinkHandle,
    pub session: Session,
    pub alive: Arc<AtomicBool>,
    pub gate: CollectionGate,
    pub gesture: GestureId,
    pub choice: u64,
    /// The hold's own level, which only its forwarded packets set.
    pub level: VoiceLevel,
}

/// Clears the hold's level however its forwarder ends, a drop included.
struct Heard(VoiceLevel);

impl Drop for Heard {
    fn drop(&mut self) {
        self.0.clear();
    }
}

/// Forwards each packet while the hold still owns the input, or zeroizes it; returns how many
/// went. A failed send cancels the gesture's collection and clears its input.
pub async fn forward(pcm: Receiver<MicPcm>, route: Forward) -> u32 {
    let Forward {
        link,
        session,
        alive,
        gate,
        gesture,
        choice,
        level,
    } = route;
    let heard = Heard(level);
    let mut count = 0;
    while let Ok(mut packet) = pcm.recv().await {
        if link.input_is(gesture)
            && alive.load(Ordering::Acquire)
            && link.choice_revision() == choice
        {
            heard.0.hear(&packet.samples);
            if link.send_data(&session, DataToBrain::MicPcm(packet)) {
                count += 1;
                continue;
            }
            heard.0.clear();
            gate.cancel(gesture);
            link.clear_input(gesture);
        } else {
            packet.samples.zeroize();
        }
    }
    count
}

impl Owner<'_> {
    /// Applies one of the source's events; `now` is read once for the call.
    pub fn source(&mut self, cx: &mut Ctx<'_>, now: Instant, event: SourceEvent<'_>) -> Steps {
        let mut steps = Steps::default();
        match event {
            SourceEvent::Started(Err(reason)) => {
                tracing::warn!(stage = ?FailureStage::CaptureStart, ?reason, "held speech input failed");
                self.end(cx, Text::HoldMicrophoneUnavailable, None, &mut steps);
            }
            SourceEvent::Started(Ok(())) => self.state.record(),
            SourceEvent::NearLimit {
                watch,
                alive,
                stamp,
            } => {
                let current = || current(cx, stamp) && cx.link.input_is(watch.gesture());
                if let Some(notice) = self.state.near_limit(watch, alive, now, current) {
                    steps.push(self.notice(notice));
                }
            }
            SourceEvent::Unavailable(watch) => {
                if !watch.retired() && self.state.recording(watch.gesture()) {
                    self.end(cx, Text::HoldUnavailable, None, &mut steps);
                }
            }
            SourceEvent::Refused(gesture) => {
                if self.state.owns(gesture) {
                    self.end(cx, Text::HoldCancelled, None, &mut steps);
                }
            }
            SourceEvent::Receipt {
                gesture,
                receipt,
                count,
            } => {
                let step = self.state.receipt(gesture, receipt, count);
                match receipt {
                    _ if step == ReceiptStep::Stale => {
                        tracing::debug!(stage = ?FailureStage::CaptureReceipt, reason = ?FailureReason::StaleReceipt, "held speech input refused");
                    }
                    Err(reason) => {
                        tracing::warn!(stage = ?FailureStage::CaptureReceipt, ?reason, "held speech input failed");
                    }
                    Ok(Finalization::Discarded(reason)) => {
                        tracing::warn!(stage = ?FailureStage::CaptureReceipt, ?reason, "held speech input ended");
                    }
                    Ok(Finalization::Released { packets }) if packets != count => {
                        tracing::warn!(stage = ?FailureStage::CaptureReceipt, reason = ?FailureReason::PacketCountMismatch, "held speech input failed");
                    }
                    Ok(Finalization::Released { .. }) => {}
                }
                match step {
                    ReceiptStep::Stale => {}
                    ReceiptStep::End(notice) => self.end(cx, notice, None, &mut steps),
                    ReceiptStep::Finish => self.finish(cx),
                }
            }
        }
        steps
    }

    /// The running receipt's recheck: a current hold that still owns its input accepts its
    /// source through `accept`. Publish the returned notice before opening its copies.
    pub fn collecting(
        &mut self,
        cx: &Ctx<'_>,
        stamp: Stamp,
        gesture: GestureId,
        accept: impl FnOnce() -> Result<(), Denied>,
    ) -> Result<Option<Text>, Denied> {
        if !current(cx, stamp) || !cx.link.input_is(gesture) {
            return Err(Denied::Stale);
        }
        self.state.collecting(gesture, accept)
    }

    /// The microphone stopped: the hold's key-up goes, and a key-up that couldn't ends the
    /// connection.
    pub fn finish(&mut self, cx: &Ctx<'_>) {
        let link = cx.link;
        let Some(hold) = self
            .state
            .finish(|session, message| link.send_control(session, message))
        else {
            return;
        };
        if link.audio_session() == kumochi_protocol::message::AudioSession::Legacy
            || link.input_is(hold.token().gesture())
        {
            tracing::warn!(stage = ?FailureStage::Release, reason = ?FailureReason::ReleaseSend, "held speech input failed");
            link.end(hold.session());
        }
    }
}

fn current(cx: &Ctx<'_>, stamp: Stamp) -> bool {
    let target = (cx.runs.thread(), cx.runs.revision());
    stamp.current(target, cx.link.choice_revision(), cx.session)
}
