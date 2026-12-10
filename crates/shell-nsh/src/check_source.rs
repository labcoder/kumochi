//! Welcome's microphone check, watched for the pump on the engine thread: its running receipt,
//! then its level and its join receipt. [`CheckMic`] awaits that receipt however the check goes,
//! so its generation retires and the next hold or check can arm.

use std::fmt;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{GestureId, MicPcm};
use kumochi_shell_core::platform::microphone::{
    MicError, MicOwner, Running, StopReason, StopReceipt,
};
use kumochi_shell_core::voice::check::hear;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::element::{background, spawn};

use crate::platform::shell::{CheckEvent, NativeEvent};

/// Where the thread that awaits a join receipt tells it.
type Receipt = Receiver<Result<StopReceipt, MicError>>;

/// The check's microphone from its start to its join receipt. Its only way out is a thread that
/// awaits that receipt: [`Self::join`]'s, or its drop's, which cancels first.
#[derive(Debug)]
pub(crate) struct CheckMic(Option<MicOwner>);

impl CheckMic {
    pub(crate) fn new(mic: MicOwner) -> Self {
        Self(Some(mic))
    }

    pub(crate) fn running(&self) -> Option<Receiver<Running>> {
        self.0.as_ref().map(|mic| mic.running.clone())
    }

    /// Call only after the pump published the check as listening.
    pub(crate) fn accept(&self, running: Running) -> Result<(), MicError> {
        self.0
            .as_ref()
            .ok_or(MicError::Stale)?
            .accept_running(running)
    }

    /// Its packets, and the receipt a thread of its own awaits.
    pub(crate) fn join(mut self) -> Option<(Receiver<MicPcm>, Receipt)> {
        let mic = self.0.take()?;
        Some((mic.pcm.clone(), retire(mic)))
    }
}

impl Drop for CheckMic {
    fn drop(&mut self) {
        if let Some(mic) = self.0.take() {
            mic.stop(StopReason::Cancel);
            drop(retire(mic));
        }
    }
}

/// Awaits `mic`'s join receipt on a thread no task's cancel can stop, so the generation retires.
fn retire(mut mic: MicOwner) -> Receipt {
    let (tell, told) = async_channel::bounded(1);
    // shortcut: a thread that can't start drops the owner, which cancels without retiring, and
    // the gate admits again only on the next link; retry the spawn if that is ever seen.
    let _unstarted = thread::Builder::new()
        .name("check receipt".into())
        .spawn(move || tell.try_send(block_on(mic.receipt())).ok());
    told
}

/// Polls `future` on this thread, parked between wakes.
fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park();
    }
}

/// What the pump asks the root to watch of the check's microphone.
pub(crate) enum CheckAsk {
    /// Its running receipt, or none as it ends without one.
    Listen(GestureId, Receiver<Running>),
    /// Hear its packets into `VoiceLevel` and await its receipt.
    Join(GestureId, CheckMic, VoiceLevel),
}

impl fmt::Debug for CheckAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Listen(gesture, _) => f.debug_tuple("Listen").field(gesture).finish(),
            Self::Join(gesture, ..) => f.debug_tuple("Join").field(gesture).finish(),
        }
    }
}

fn tell(natives: &Sender<NativeEvent>, event: CheckEvent) {
    natives.try_send(NativeEvent::Check(event)).ok();
}

pub(crate) fn run(ask: CheckAsk, natives: &Sender<NativeEvent>) {
    let natives = natives.clone();
    match ask {
        CheckAsk::Listen(gesture, running) => {
            spawn(async move {
                let running = running.recv().await.ok();
                tell(&natives, CheckEvent::Running(gesture, running));
            });
        }
        CheckAsk::Join(gesture, mic, level) => {
            let Some((pcm, receipt)) = mic.join() else {
                return;
            };
            let heard = natives.clone();
            // Off the engine, like the hold's forwarder: one level and one zeroize per chunk.
            drop(background(hear(pcm, level, move || {
                tell(&heard, CheckEvent::Heard(gesture));
            })));
            spawn(async move {
                let receipt = receipt.recv().await.unwrap_or(Err(MicError::Unconfirmed));
                tell(&natives, CheckEvent::Receipt(gesture, receipt));
            });
        }
    }
}
