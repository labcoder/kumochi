//! The dispatcher that steps each gesture's gate (`kumochi_shell_core::voice::gates`).

use std::time::Duration;

use gpui_kit::{BackgroundExecutor, Task};
use kumochi_protocol::message::ControlToBrain;
pub(in crate::presence) use kumochi_shell_core::voice::Offer;
use kumochi_shell_core::voice::gates::After;
pub(super) use kumochi_shell_core::voice::gates::RECHECK;
pub(in crate::presence) use kumochi_shell_core::voice::gates::{Gates, HoldBack};
use kumochi_shell_core::voice::owner::{Ctx, Owner};

use super::{Context, FailureReason, FailureStage, Presence};
use crate::strings::Text;

#[cfg(test)]
mod tests;

/// Pokes the dispatcher once `delay` has passed.
pub(super) fn poke_after(
    gates: &Gates,
    executor: &BackgroundExecutor,
    delay: Duration,
) -> Task<()> {
    let (poke, timer) = (gates.poker(), executor.timer(delay));
    executor.spawn(async move {
        timer.await;
        let _woken = poke.try_send(());
    })
}

impl Presence {
    /// Starts the one dispatcher, which runs after whatever delivery poked it.
    pub(in crate::presence) fn dispatcher(&mut self, cx: &mut Context<'_, Self>) {
        let pokes = self.voice.gates.pokes();
        cx.spawn(async move |this, cx| {
            while pokes.recv().await.is_ok() {
                if this.update(cx, Self::dispatch).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.forward_changes(cx);
    }

    /// The only reader of the owner's changes, which are hints: each pokes the dispatcher.
    pub(in crate::presence) fn forward_changes(&self, cx: &mut Context<'_, Self>) {
        let (changes, poke) = (self.link.output().changes(), self.voice.gates.poker());
        cx.background_executor()
            .spawn(async move {
                while changes.recv().await.is_ok() {
                    let _woken = poke.try_send(());
                }
            })
            .detach();
    }

    /// Steps every gate once; the only place a gate retires.
    pub(in crate::presence) fn dispatch(&mut self, cx: &mut Context<'_, Self>) {
        let executor = cx.background_executor().clone();
        let now = executor.now();
        let (owner, ctx) = owner!(self);
        let after = owner.dispatch(&ctx, &self.pending_stops, now);
        let gates = &self.voice.gates;
        self.voice.wake = gates.deadline(now).map(|at| {
            poke_after(
                gates,
                &executor,
                at.saturating_duration_since(executor.now()),
            )
        });
        for step in after {
            match step {
                After::End(gesture, text) => {
                    if self
                        .voice
                        .state
                        .pending
                        .as_ref()
                        .is_some_and(|hold| hold.token().gesture() == gesture)
                    {
                        tracing::debug!(stage = ?FailureStage::Inhibit, reason = ?text, "held speech input refused");
                        self.end_voice(text, cx);
                    }
                }
                After::Start(reserved) => self.open_microphone(reserved, cx),
                After::Retired(gesture) => {
                    if self.voice.state.retired(gesture) {
                        self.finish_voice();
                    }
                }
                // The link keeps the proof owed, and replays it on the next connection.
                After::Stopped(gesture, session) => {
                    if !self.link.is_quitting()
                        && !self
                            .link
                            .send_control(&session, ControlToBrain::VoiceHoldStopped { gesture })
                        && self
                            .session
                            .as_ref()
                            .is_some_and(|current| current.generation() == session.generation())
                    {
                        tracing::warn!(stage = ?FailureStage::Release, reason = ?FailureReason::StopSend, "held speech input failed");
                        self.end_session(&session, cx).detach();
                    }
                }
                // A hold's own failure notice stays until the hold is gone.
                After::Unconfirmed => {
                    if self.voice.state.pending.is_none()
                        && self.voice.state.status != Some(Text::HoldUnconfirmed)
                    {
                        self.voice_notice(Text::HoldUnconfirmed, cx);
                    }
                }
            }
        }
        self.resume_cut(cx);
        self.refresh_speech(cx);
    }
}
