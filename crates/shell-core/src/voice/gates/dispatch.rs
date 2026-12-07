//! The dispatcher's decisions: each gate's step, its admitted hold's wait and its retirement.

use std::time::Instant;

use kumochi_protocol::message::GestureId;

use super::{Authority, Gate, Gates, RECHECK, Stage, due};
use crate::link::Session;
use crate::link::output::{Denied, InhibitToken, Retirement};
use crate::link::policy::SpeakerStops;
use crate::platform::microphone::{Mode, Reserved};
use crate::strings::Text;
use crate::voice::owner::{Ctx, Owner};
use crate::voice::{Source, State};

/// What the host does once no gate is borrowed, in order.
pub enum After {
    /// End the pending hold, if it is still this gesture's, with this notice.
    End(GestureId, Text),
    Retired(GestureId),
    Start(Reserved),
    /// Tell the session the hold stopped; a refused send ends that session if it is current.
    Stopped(GestureId, Session),
    Unconfirmed,
}

impl Owner<'_> {
    /// Steps every gate once at `now`; the only place a gate retires.
    pub fn dispatch(
        &mut self,
        cx: &Ctx<'_>,
        stops: &SpeakerStops<Session>,
        now: Instant,
    ) -> Vec<After> {
        let (state, gates) = (&*self.state, self.gates);
        let current = (cx.link.link_generation(), cx.link.choice_revision());
        let mut after = Vec::new();
        gates.retain(|gate| step(gate, gates, state, cx, stops, now, current, &mut after));
        after
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one dispatch's borrows, passed down unchanged"
)]
fn step(
    gate: &mut Gate,
    gates: &Gates,
    state: &State,
    cx: &Ctx<'_>,
    stops: &SpeakerStops<Session>,
    now: Instant,
    current: (u64, u64),
    after: &mut Vec<After>,
) -> bool {
    let output = cx.link.output();
    gate.wake = None;
    if matches!(gate.stage, Stage::Ending) {
        return retire(gate, gates, cx, stops, now, after);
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
                Err(Denied::Busy | Denied::Inhibited) if gate.recheck(now) => Authority::Acquiring,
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
                && let Err(text) = wait(gate, &token, gates, state, cx, now, after)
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
    gate: &mut Gate,
    token: &InhibitToken,
    gates: &Gates,
    state: &State,
    cx: &Ctx<'_>,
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
    let Some(hold) = state.pending.as_ref().filter(|hold| {
        hold.token().gesture() == gate.gesture
            && matches!(hold.source(), Source::Waiting)
            && hold.terminal().is_none()
    }) else {
        return Ok(());
    };
    let target = (cx.runs.thread(), cx.runs.revision());
    if !gates.on()
        || !hold
            .stamp()
            .current(target, cx.link.choice_revision(), cx.session)
        || !cx.link.input_is(gate.gesture)
        || hold.token().mode(&hold.session().alive(), now) != Ok(Mode::Preparing)
    {
        return Err(Text::HoldCancelled);
    }
    let output = cx.link.output();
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
fn retire(
    gate: &mut Gate,
    gates: &Gates,
    cx: &Ctx<'_>,
    stops: &SpeakerStops<Session>,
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
    if !stops.is_empty() || gates.held_back() {
        gate.authority = Authority::Held(token);
        return true;
    }
    match cx.link.output().retire(token, how) {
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
