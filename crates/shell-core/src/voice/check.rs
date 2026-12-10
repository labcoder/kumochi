//! Welcome's microphone check: one session on the link's gate, heard and never sent. It starts
//! the hold's microphone owner, keeps only the latest level and always ends by cancelling
//! (voice.md).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use async_channel::Receiver;
use kumochi_protocol::message::{GestureId, MicPcm};
use zeroize::Zeroize as _;

use super::level::VoiceLevel;
use super::source::Heard;
use crate::link::Session;
use crate::platform::microphone::{
    CollectionGate, Finalization, Generation, MicError, Reserved, Running, StopReceipt,
};
use crate::strings::Text;

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;

/// The level the check counts as heard. A guess, about -40 dBFS RMS: speech at arm's length
/// rather than room hiss, until the owner's ear sets it on real microphones.
pub const HEARD: f32 = 0.25;

/// Welcome's microphone check: one session on the link's gate, heard and never sent.
#[derive(Default)]
pub struct MicCheck {
    phase: Phase,
    level: VoiceLevel,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Opening(Generation),
    Listening(Generation),
    Closing(Generation),
}

/// What an open asks of the host.
#[derive(Debug)]
pub enum Opened {
    /// Start the microphone owner on this claim and session permit.
    Start(Reserved, Arc<AtomicBool>),
    /// Nothing opened; show this notice.
    Refused(Text),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnRunning {
    /// Publish the check as listening, then accept the running receipt.
    Accept,
    /// Ended, stale or never running: the owner stops.
    Stop,
}

impl MicCheck {
    /// Arms the gesture after the gate's latest and claims its start; a hold or an earlier check
    /// that hasn't retired refuses it.
    pub fn open(&mut self, gate: &CollectionGate, session: &Session) -> Opened {
        let opened = gate.arm_next().and_then(|generation| {
            let reserved = generation.reserve_with_tuning(session.shell_tuning())?;
            Ok((generation, reserved))
        });
        let Ok((generation, reserved)) = opened else {
            return Opened::Refused(Text::OnboardingVoiceCheckBusy);
        };
        self.phase = Phase::Opening(generation);
        Opened::Start(reserved, session.alive())
    }

    /// The owner's start: a failed one retired the generation, so the check is idle again.
    pub fn started(&mut self, result: Result<(), MicError>) -> Option<Text> {
        let error = result.err()?;
        self.phase = Phase::Idle;
        notice(error)
    }

    /// The owner's running receipt, or `None` when it ended without one. Only the opening
    /// check's own gesture listens; a `None` ends it.
    pub fn running(&mut self, gesture: GestureId, running: Option<Running>) -> OnRunning {
        match std::mem::take(&mut self.phase) {
            Phase::Opening(generation) if generation.gesture() == gesture => {
                if running.is_some_and(|running| running.gesture == gesture) {
                    self.phase = Phase::Listening(generation);
                    return OnRunning::Accept;
                }
                generation.cancel();
                self.phase = Phase::Closing(generation);
            }
            phase => self.phase = phase,
        }
        OnRunning::Stop
    }

    /// Every exit: idempotent, and cancels (never releases) the check's own generation.
    pub fn end(&mut self, gate: &CollectionGate) {
        self.phase = match std::mem::take(&mut self.phase) {
            Phase::Opening(generation) | Phase::Listening(generation) => {
                gate.cancel(generation.gesture());
                Phase::Closing(generation)
            }
            phase => phase,
        };
    }

    /// The owner's join receipt: the check is idle again, with the notice its end leaves.
    pub fn receipt(
        &mut self,
        gesture: GestureId,
        receipt: Result<StopReceipt, MicError>,
    ) -> Option<Text> {
        if self.gesture() != Some(gesture) {
            return None;
        }
        self.phase = Phase::Idle;
        match receipt {
            Ok(StopReceipt {
                finalization: Finalization::Discarded(error),
                ..
            }) => notice(error),
            Ok(_) => Some(Text::HoldFailed),
            Err(_) => Some(Text::HoldUnavailable),
        }
    }

    pub fn listening(&self) -> bool {
        matches!(self.phase, Phase::Listening(_))
    }

    /// The check's generation until its receipt.
    pub fn gesture(&self) -> Option<GestureId> {
        match &self.phase {
            Phase::Idle => None,
            Phase::Opening(generation)
            | Phase::Listening(generation)
            | Phase::Closing(generation) => Some(generation.gesture()),
        }
    }

    pub fn level(&self) -> &VoiceLevel {
        &self.level
    }
}

impl fmt::Debug for MicCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let phase = match self.phase {
            Phase::Idle => "Idle",
            Phase::Opening(_) => "Opening",
            Phase::Listening(_) => "Listening",
            Phase::Closing(_) => "Closing",
        };
        f.debug_struct("MicCheck")
            .field("phase", &phase)
            .finish_non_exhaustive()
    }
}

/// A user's own stop or a lost session ends quietly; the rest borrow the hold's notices.
fn notice(error: MicError) -> Option<Text> {
    match error {
        MicError::Cancelled | MicError::SessionLost | MicError::Deadline => None,
        MicError::Unconfirmed => Some(Text::HoldUnavailable),
        MicError::Stale | MicError::Discontinuity | MicError::Timestamp | MicError::Overflow => {
            Some(Text::HoldFailed)
        }
        // Unavailable, Permission, Format and, off Windows, Unsupported.
        _ => Some(Text::HoldMicrophoneUnavailable),
    }
}

/// Stores each chunk's level and zeroizes the chunk, calls `heard` once at the first chunk at
/// [`HEARD`] or louder, and clears the level however it ends; returns how many chunks came.
pub async fn hear(pcm: Receiver<MicPcm>, level: VoiceLevel, heard: impl FnOnce()) -> u32 {
    let level = Heard(level);
    let mut heard = Some(heard);
    let mut count = 0;
    while let Ok(mut packet) = pcm.recv().await {
        level.0.hear(&packet.samples);
        packet.samples.zeroize();
        count += 1;
        if level.0.read() >= HEARD
            && let Some(heard) = heard.take()
        {
            heard();
        }
    }
    count
}
