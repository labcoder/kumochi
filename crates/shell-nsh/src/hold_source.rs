//! The admitted hold's microphone, watched for the pump on the engine thread: its running receipt,
//! its near limit and the mode that ends it, then its packets and receipt once the pump decided
//! the running one. Each is told to the pump as a `Mic` event, in the order it came.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_protocol::message::ControlToBrain;
use kumochi_shell_core::link::policy::Sent;
use kumochi_shell_core::platform::microphone::{Mode, POLL};
use kumochi_shell_core::voice::source::forward;
use kumochi_shell_core::voice::{FailureReason, FailureStage};
use nsh_core::element::{background, spawn, timer};

use crate::platform::shell::{Join, Listen, MicEvent, NativeEvent};

/// How long before the hold's limit the pump hears of it.
const WARNING: Duration = Duration::from_secs(5);

fn tell(natives: &Sender<NativeEvent>, event: MicEvent) {
    natives.try_send(NativeEvent::Mic(event)).ok();
}

/// Tells the pump `listen`'s running receipt, its near limit and the mode that ends it.
pub(crate) fn listen(listen: Listen, natives: &Sender<NativeEvent>) {
    let Listen {
        watch,
        alive,
        stamp,
        drain,
        running,
    } = listen;
    let gesture = watch.gesture();
    let poll = natives.clone();
    // The near limit rides the mode poll, so it goes with the hold.
    let mut near = watch.hold_deadline().checked_sub(WARNING);
    spawn(async move {
        while !watch.retired() {
            timer(POLL).await;
            if near.is_some_and(|at| Instant::now() >= at) && !watch.retired() {
                near = None;
                let warned = MicEvent::NearLimit(watch.clone(), Arc::clone(&alive), stamp);
                tell(&poll, warned);
            }
            if !matches!(
                watch.mode(&alive, Instant::now()),
                Ok(Mode::Preparing | Mode::Collecting)
            ) {
                timer(drain).await;
                tell(&poll, MicEvent::Unavailable(watch));
                break;
            }
        }
    });
    let natives = natives.clone();
    spawn(async move {
        let running = running.recv().await.ok();
        tell(&natives, MicEvent::Running(gesture, running));
    });
}

/// Forwards `join`'s packets and awaits its receipt: the pump hears first that it came, then,
/// with its packets gone and the brain told the hold stopped, what it says.
pub(crate) fn join(join: Join, natives: &Sender<NativeEvent>) {
    let Join {
        mut mic,
        token,
        route,
        session,
    } = join;
    let natives = natives.clone();
    spawn(async move {
        let (link, gesture) = (route.link.clone(), route.gesture);
        // Off the engine, as its sends may wait on the link's locks.
        let forwarded = background(forward(mic.pcm.clone(), route));
        let receipt = mic.receipt().await;
        tell(&natives, MicEvent::Received(token));
        let count = if receipt.is_ok() {
            forwarded.await.unwrap_or_default()
        } else {
            forwarded.abort();
            0
        };
        let stopped = (receipt.is_ok() && !link.is_quitting()).then(|| {
            let stopped = ControlToBrain::VoiceHoldStopped { gesture };
            let sent = Sent::send(
                stopped,
                |message| link.send_control(&session, message),
                || session.open(),
            );
            if !sent.told() {
                tracing::warn!(stage = ?FailureStage::CaptureReceipt, reason = ?FailureReason::StopSend, "held speech input failed");
            }
            (session, sent)
        });
        let receipt = receipt.map(|receipt| receipt.finalization);
        tell(
            &natives,
            MicEvent::Receipt {
                gesture,
                receipt,
                count,
                stopped,
            },
        );
    });
}
