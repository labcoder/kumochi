//! The dispatcher that steps each gesture's gate (`kumochi_shell_core::voice::gates`).

use std::time::{Duration, Instant};

use gpui_kit::{BackgroundExecutor, Task};
use kumochi_protocol::message::{ControlToBrain, GestureId};
use kumochi_shell_core::link::output::{Denied, InhibitToken, Retirement};
pub(in crate::presence) use kumochi_shell_core::voice::Offer;
pub(super) use kumochi_shell_core::voice::gates::RECHECK;
use kumochi_shell_core::voice::gates::{Authority, Gate, Stage, due};
pub(in crate::presence) use kumochi_shell_core::voice::gates::{Gates, HoldBack};

use super::{Context, FailureReason, FailureStage, Presence, Session, Source};
use crate::platform::microphone::{Mode, Reserved};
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

/// What the dispatcher does once no gate is borrowed.
enum After {
    End(GestureId, Text),
    Retired(GestureId),
    Start(Reserved),
    Stopped(GestureId, Session),
    Unconfirmed,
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
        let current = (self.link.link_generation(), self.link.choice_revision());
        let gates = self.voice.gates.clone();
        let mut after = Vec::new();
        gates.retain(|gate| self.step(gate, &gates, now, current, &mut after));
        self.voice.wake = gates.deadline(now).map(|at| {
            poke_after(
                &gates,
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

    fn step(
        &self,
        gate: &mut Gate,
        gates: &Gates,
        now: Instant,
        current: (u64, u64),
        after: &mut Vec<After>,
    ) -> bool {
        let output = self.link.output();
        gate.wake = None;
        if matches!(gate.stage, Stage::Ending) {
            return self.retire_gate(gate, gates, now, after);
        }
        match std::mem::replace(&mut gate.authority, Authority::None) {
            Authority::Acquiring => {
                // Only for the original gesture, on its own link and settings.
                if (gate.session, gate.choice) != current || !gates.on() {
                    return false;
                }
                gate.authority = match output.acquire(gate.gesture) {
                    // A recognition waiting on it binds on the next step.
                    Ok(token) => {
                        gates.poke();
                        Authority::Held(token)
                    }
                    Err(Denied::Busy | Denied::Inhibited) if gate.recheck(now) => {
                        Authority::Acquiring
                    }
                    Err(_) => {
                        after.push(After::End(gate.gesture, Text::TurnBusy));
                        Authority::None
                    }
                };
            }
            Authority::Transferring(token) => match output.transfer(&token, gate.gesture) {
                Ok(moved) => {
                    gates.poke();
                    gate.authority = Authority::Held(moved);
                }
                Err(Denied::Busy) if gate.recheck(now) => {
                    gate.authority = Authority::Transferring(token);
                }
                // The first tap's token retires, and this gesture gets nothing.
                Err(_) => {
                    gate.authority = Authority::Held(token);
                    gate.stage = Stage::Ending;
                    gates.poke();
                    after.push(After::End(gate.gesture, Text::TurnBusy));
                }
            },
            Authority::Held(token) => {
                if let (false, Some(mic)) = (gate.bound, &gate.mic) {
                    match output.bind_mic(&token, mic) {
                        Ok(()) => gate.bound = true,
                        Err(Denied::Busy) if gate.recheck(now) => {}
                        Err(_) => {
                            gate.stage = Stage::Ending;
                            gates.poke();
                            after.push(After::End(gate.gesture, Text::TurnBusy));
                        }
                    }
                }
                if gate.bound
                    && let Err(text) = self.wait(gate, &token, gates, now, after)
                {
                    after.push(After::End(gate.gesture, text));
                }
                gate.authority = Authority::Held(token);
            }
            Authority::None => {}
        }
        true
    }

    /// One check of an admitted hold: its deadline, today's checks, its claim and its start.
    /// `Err` ends the hold with that notice. Wakes never refill the budget or move the deadline.
    fn wait(
        &self,
        gate: &mut Gate,
        token: &InhibitToken,
        gates: &Gates,
        now: Instant,
        after: &mut Vec<After>,
    ) -> Result<(), Text> {
        let Stage::Admitted {
            deadline: Some(at), ..
        } = &gate.stage
        else {
            return Ok(());
        };
        if due(*at, now) {
            return Err(Text::HoldCancelled);
        }
        let Some(hold) = self.voice.state.pending.as_ref().filter(|hold| {
            hold.token().gesture() == gate.gesture
                && matches!(hold.source(), Source::Waiting)
                && hold.terminal().is_none()
        }) else {
            return Ok(());
        };
        if !gates.on()
            || !self.voice_current(hold.stamp())
            || !self.link.input_is(gate.gesture)
            || hold.token().mode(&hold.session().alive(), Instant::now()) != Ok(Mode::Preparing)
        {
            return Err(Text::HoldCancelled);
        }
        let output = self.link.output();
        let claimed = match output.claim(token, hold.session().generation()) {
            Ok(claimed) => claimed,
            Err(Denied::Opening | Denied::NotQuiet) => return Ok(()),
            Err(Denied::Busy) if gate.recheck(now) => return Ok(()),
            Err(_) => return Err(Text::TurnBusy),
        };
        match output.start_mic_with_tuning(&claimed, hold.session().shell_tuning()) {
            Ok(reserved) => {
                gate.stage = Stage::Admitted {
                    deadline: None,
                    claim: Some(claimed),
                };
                after.push(After::Start(reserved));
                Ok(())
            }
            Err(Denied::Busy) if gate.recheck(now) => Ok(()),
            Err(_) => Err(Text::TurnBusy),
        }
    }

    /// False once the gate is gone.
    fn retire_gate(
        &self,
        gate: &mut Gate,
        gates: &Gates,
        now: Instant,
        after: &mut Vec<After>,
    ) -> bool {
        let token = match std::mem::replace(&mut gate.authority, Authority::None) {
            Authority::Held(token) | Authority::Transferring(token) => token,
            Authority::Acquiring | Authority::None => {
                forget(gate, after);
                return false;
            }
        };
        let how = match (&gate.mic, gate.bound) {
            (Some(mic), true) if mic.finished() || gate.received => Retirement::Retired,
            (Some(_), true) => Retirement::Unstarted,
            _ => Retirement::NoMic,
        };
        // A resume never overtakes a speaker stop a busy owner hasn't taken, an undecided Esc,
        // or the end of a session whose brain refused a stop.
        if !self.pending_stops.is_empty() || gates.held_back() {
            gate.authority = Authority::Held(token);
            return true;
        }
        match self.link.output().retire(token, how) {
            Ok(()) => {
                after.push(After::Retired(gate.gesture));
                forget(gate, after);
                false
            }
            // A stale token's owner let it go: its unstarted generation is still discarded here.
            Err((_, Denied::Stale)) => {
                forget(gate, after);
                false
            }
            Err((token, Denied::Busy)) => {
                // The receipt may already have come, and nothing else will poke.
                gate.authority = Authority::Held(token);
                gate.wake = Some(now + RECHECK);
                true
            }
            // Started, so not discarded: the physical receipt pokes.
            Err((token, Denied::Inhibited)) if matches!(how, Retirement::Unstarted) => {
                gate.authority = Authority::Held(token);
                true
            }
            Err((token, _)) => {
                gate.authority = Authority::Held(token);
                after.push(After::Unconfirmed);
                true
            }
        }
    }
}

/// A gone gate's unstarted generation is discarded, once, and its session told.
fn forget(gate: &Gate, after: &mut Vec<After>) {
    let discarded = gate
        .mic
        .as_ref()
        .is_none_or(|mic| mic.discard_unstarted().is_ok() || mic.finished());
    if let (Some(session), true) = (&gate.tell, discarded) {
        after.push(After::Stopped(gate.gesture, session.clone()));
    }
}
