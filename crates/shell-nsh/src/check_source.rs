//! Welcome's microphone check, watched for the pump on the engine thread: its running receipt,
//! then its level and its join receipt.

use std::fmt;

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::GestureId;
use kumochi_shell_core::platform::microphone::{MicOwner, Running};
use kumochi_shell_core::voice::check::hear;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::element::{background, spawn};

use crate::platform::shell::{CheckEvent, NativeEvent};

/// What the pump asks the root to watch of the check's microphone.
pub(crate) enum CheckAsk {
    /// Its running receipt, or none as it ends without one.
    Listen(GestureId, Receiver<Running>),
    /// Hear its packets into `VoiceLevel` and await its receipt.
    Join(GestureId, MicOwner, VoiceLevel),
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
        CheckAsk::Join(gesture, mut mic, level) => {
            let heard = natives.clone();
            // Off the engine, like the hold's forwarder: one level and one zeroize per chunk.
            drop(background(hear(mic.pcm.clone(), level, move || {
                tell(&heard, CheckEvent::Heard(gesture));
            })));
            spawn(async move {
                let receipt = mic.receipt().await;
                tell(&natives, CheckEvent::Receipt(gesture, receipt));
            });
        }
    }
}
