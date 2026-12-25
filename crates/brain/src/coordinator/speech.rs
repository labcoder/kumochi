//! A spoken run's speech, wired to the run: the run's [`Reply`] decides, and this module carries
//! its [`Speech`] out as effects and routes the shell's and the pump's reports back to it.
//!
//! - **One completion predicate.** [`Coordinator::complete`] is the only place a run ends
//!   `Done`: the round finished, nothing is outstanding, the drawing settled, and the reply is
//!   final. Until then the run waits with `finishing` set, which is Draining; the core loop's
//!   settle pass re-checks it after every input.
//! - **One revoke** on every other ending, and a terminal that waits for both the store and the
//!   shell's quiet answer.

use std::fmt;
use std::time::Duration;

use kumochi_protocol::message::{
    ControlToShell, DataToShell, MAX_SEGMENTS_PER_RUN, Narration, OutputGeneration, RunId,
    SegmentId,
};

use super::{Coordinator, Effect, Input, Notify, Run, Stale};
use crate::store::{Interruption, RunEnd};
use crate::voice::pump::OutputMode;
use crate::voice::reply::{Failure, Refused, Reply, ReportMode, Revoker, Speech};

/// How long a draining run may go without progress before its speech is revoked [guess].
pub const DRAIN_STALL: Duration = Duration::from_secs(5);
/// How long the shell has to go quiet after a revoke before its connection ends [guess].
pub const QUIET_TIMEOUT: Duration = Duration::from_secs(2);

/// What TTS made of a segment, as the pump forwards it. Its Debug shows only lengths.
#[derive(Clone, PartialEq, Eq)]
pub enum Synthesized {
    /// Audio at the output rate.
    Audio(Vec<i16>),
    /// The segment is finished.
    Done,
    /// The segment failed; with `run`, TTS can't speak the rest of the run either.
    Failed {
        /// The failure covers the whole run.
        run: bool,
    },
}

impl fmt::Debug for Synthesized {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Audio(samples) => f
                .debug_struct("Audio")
                .field("samples", &samples.len())
                .finish(),
            Self::Done => f.write_str("Done"),
            Self::Failed { run } => f.debug_struct("Failed").field("run", run).finish(),
        }
    }
}

impl Coordinator {
    /// The run ends `Done` once its speech is final; until then it drains, and the shell is told
    /// once that only speech is left. While a delete holds back a step of the run, it isn't told:
    /// that step may still come, and a stop then ends the drawing too.
    pub(super) fn complete(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        self.current(run)?.finishing = true;
        self.fence_mcp(effects);
        let step_held = self.holds_step(run);
        let current = self.current(run)?;
        if let Some(reply) = &mut current.reply {
            let mut out = Vec::new();
            let writing = !reply.is_closed();
            reply.close(&mut out);
            carry(current, out, effects);
            if !reply_final(current) {
                if writing && !step_held {
                    carry_data(current, DataToShell::ReplyWritten { run }, effects);
                }
                return Ok(());
            }
        }
        let done = self.take(run)?;
        self.end(done, RunEnd::Done, None, Notify::Shell, effects);
        Ok(())
    }

    /// The shell's stop of the current run ends its speech. A run still writing ends with it; a
    /// fully written one stays current until the shell is quiet, then ends `Done`.
    pub(super) fn stop_current(
        &mut self,
        run: RunId,
        revealed: Option<Vec<u32>>,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let current = self.current(run)?;
        revoke(current, Revoker::Shell, effects);
        if current.reply.as_ref().is_some_and(Reply::is_closed) {
            return Ok(());
        }
        let stopped = RunEnd::Interrupted(Interruption::Stop);
        let current = self.take(run)?;
        self.end(current, stopped, revealed, Notify::Shell, effects);
        Ok(())
    }

    pub(super) fn reserve_say(
        current: &mut Run,
        say: &str,
        effects: &mut Vec<Effect>,
    ) -> Option<SegmentId> {
        let mut out = Vec::new();
        let reserved = current.reply.as_mut()?.reserve_say(say, &mut out);
        carry(current, out, effects);
        reserved
    }

    /// A scene failed: its say segments are dropped from the run that drew it.
    pub(super) fn step_failed(
        &mut self,
        run: RunId,
        scene: kumochi_protocol::message::SceneId,
        effects: &mut Vec<Effect>,
    ) {
        if let Ok(found) = self.find(run)
            && let Some(reply) = &mut found.reply
        {
            let mut out = Vec::new();
            reply.step_failed(scene, &mut out);
            carry(found, out, effects);
        }
    }

    /// The text of the engine's delta joins its run's speech.
    pub(super) fn spoken_text(&mut self, run: RunId, delta: &str, effects: &mut Vec<Effect>) {
        if let Ok(current) = self.current(run)
            && let Some(reply) = &mut current.reply
        {
            let mut out = Vec::new();
            reply.text(delta, &mut out);
            carry(current, out, effects);
        }
    }

    /// The provider closed its run's text, so its unspoken tail is spoken now.
    pub(super) fn spoken_text_closed(&mut self, run: RunId, effects: &mut Vec<Effect>) {
        if let Ok(current) = self.current(run)
            && let Some(reply) = &mut current.reply
        {
            let mut out = Vec::new();
            reply.text_closed(&mut out);
            carry(current, out, effects);
        }
    }

    /// The shell's output device; one at or below a withdrawn generation stays withdrawn.
    fn announce(
        &mut self,
        output: (u32, OutputGeneration, ReportMode),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let (_, generation, _) = output;
        if self
            .withdrawn
            .is_some_and(|withdrawn| generation.0 <= withdrawn.0)
        {
            return false;
        }
        self.output = Some(output);
        if let Some(current) = self.current.live_mut()
            && let Some(reply) = &mut current.reply
        {
            let mut out = Vec::new();
            reply.output(generation, &mut out);
            carry(current, out, effects);
        }
        true
    }

    pub(crate) fn register_queued_output(
        &mut self,
        rate: u32,
        generation: OutputGeneration,
        narration: Narration,
    ) -> Result<Vec<Effect>, Stale> {
        let mut effects = Vec::new();
        if !self.announce((rate, generation, ReportMode::Queued), &mut effects) {
            return Err(Stale);
        }
        self.narration = Some(narration);
        Ok(effects)
    }

    /// Only a conducted pair times a Speak to its first PCM.
    pub(crate) fn output_mode(&self) -> OutputMode {
        if self.narration == Some(Narration::Conducted) {
            OutputMode::Conducted
        } else {
            OutputMode::Legacy
        }
    }

    fn voice_removed(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        if self.has_preview(run) {
            self.revoke_preview(run, effects);
        } else {
            revoke(self.current(run)?, Revoker::Brain, effects);
        }
        Ok(())
    }

    pub(super) fn speech_input(
        &mut self,
        input: Input,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let run = match input {
            Input::AudioOutput { rate, generation } => {
                self.announce((rate, generation, ReportMode::Legacy), effects);
                return Ok(());
            }
            Input::AudioOutputUnavailable { generation } => {
                if self
                    .output
                    .is_some_and(|(_, current, _)| current == generation)
                {
                    self.output = None;
                    self.withdrawn = Some(generation);
                    if let Some(current) = self.current.live_mut()
                        && let Some(reply) = &mut current.reply
                    {
                        let mut out = Vec::new();
                        reply.withdrawn(generation, &mut out);
                        carry(current, out, effects);
                    }
                }
                return Ok(());
            }
            Input::VoiceRemoved { run } => return self.voice_removed(run, effects),
            Input::SpokenReplies { language } => {
                self.spoken = language;
                return Ok(());
            }
            Input::DrainTimeout { run, epoch } => {
                if self.has_preview(run) {
                    if self.preview_stalled(run, epoch) {
                        self.revoke_preview(run, effects);
                    }
                    return Ok(());
                }
                let current = self.current(run)?;
                if !current
                    .reply
                    .as_ref()
                    .is_some_and(|reply| reply.stalled(epoch))
                {
                    return Err(Stale);
                }
                let stalled = self.take(run)?;
                let stopped = RunEnd::Interrupted(Interruption::Stop);
                self.end(stalled, stopped, None, Notify::Shell, effects);
                return Ok(());
            }
            Input::QuietTimeout { run } => {
                if self.has_preview(run) {
                    effects.push(Effect::Broken("preview speech never went quiet"));
                    return Ok(());
                }
                let shell = self
                    .find(run)?
                    .ending
                    .as_ref()
                    .is_none_or(|ending| ending.notify == Notify::Shell);
                let reply = self.find(run)?.reply.as_ref().ok_or(Stale)?;
                if !shell || !reply.revoked() || reply.is_final() {
                    return Err(Stale);
                }
                effects.push(Effect::Broken("speech never went quiet"));
                return Ok(());
            }
            Input::Tts { run, .. }
            | Input::SpeechProgress { run, .. }
            | Input::SegmentPlayed { run, .. }
            | Input::SpeechStopped { run, .. } => run,
            Input::SpeechRetired(receipt) => receipt.run,
            Input::SpeechDecision(key, _) => key.run,
            _ => unreachable!("only speech inputs are routed here"),
        };
        if self.has_preview(run) {
            return self.preview_report(run, input, effects);
        }
        // A run this connection started and already released still owes its decision receipt.
        if let Input::SpeechDecision(key, _) = input
            && self.narration == Some(Narration::Conducted)
            && self.find(run).is_err()
            && (self.session_start..=self.last_run).contains(&run)
            && self
                .output
                .is_some_and(|(_, output, _)| output == key.output)
            && key.segment.0 < MAX_SEGMENTS_PER_RUN
        {
            effects.push(Effect::Control(ControlToShell::SpeechDecisionTaken(key)));
            return Ok(());
        }
        let found = self.find(run)?;
        let reply = found.reply.as_mut().ok_or(Stale)?;
        let mut out = Vec::new();
        let reported = report(reply, input, &mut out)?;
        carry(found, out, effects);
        if reported.is_err() {
            effects.push(Effect::Broken("a speech report that can't be true"));
        }
        self.release(run, effects);
        Ok(())
    }
}

pub(super) fn report(
    reply: &mut Reply,
    input: Input,
    out: &mut Vec<Speech>,
) -> Result<Result<(), Refused>, Stale> {
    Ok(match input {
        Input::Tts { segment, made, .. } => {
            match made {
                Synthesized::Audio(samples) => reply.pcm(segment, samples, out),
                Synthesized::Done => reply.done(segment, out),
                Synthesized::Failed { run } => {
                    let failure = if run { Failure::Run } else { Failure::Segment };
                    reply.failed(segment, failure, out);
                }
            }
            Ok(())
        }
        Input::SpeechProgress {
            segment, sample, ..
        } => reply.progress(segment, sample, out),
        Input::SegmentPlayed {
            segment, samples, ..
        } => reply.played(segment, samples, out),
        Input::SpeechRetired(receipt) => reply.retired(receipt, out),
        Input::SpeechDecision(key, decision) => reply.decide(key, decision, out),
        Input::SpeechStopped { cursor, .. } => {
            // A second answer, for a Stop that crossed a revoke, changes nothing.
            if !reply.revoked() || reply.is_final() {
                return Err(Stale);
            }
            reply.stopped(cursor)
        }
        _ => unreachable!("matched above"),
    })
}

/// Stops a run's speech for good, when it has any.
pub(super) fn revoke(run: &mut Run, by: Revoker, effects: &mut Vec<Effect>) {
    if let Some(reply) = &mut run.reply {
        let mut out = Vec::new();
        reply.revoke(by, &mut out);
        carry(run, out, effects);
    }
}

fn reply_final(run: &Run) -> bool {
    run.reply.as_ref().is_none_or(Reply::is_final)
}

/// One narration timing line for a spoken run: the run, its kind and a sentence's segment, never
/// text. The line's own time says when. A run without speech logs none.
pub(super) fn narration(run: &Run, kind: &'static str, segment: Option<SegmentId>) {
    if run.reply.is_some() {
        tracing::info!(
            run = run.id.0,
            kind,
            segment = segment.map(|s| s.0),
            "narration"
        );
    }
}

#[derive(Debug, Default)]
pub(super) enum Hints {
    #[default]
    BeforeText,
    Open(u32),
    Off,
}

pub(super) fn first_reply_text(run: &mut Run, effects: &mut Vec<Effect>) {
    if !matches!(run.progress.speech_hints, Hints::BeforeText) {
        return;
    }
    if run
        .reply
        .as_ref()
        .is_some_and(Reply::announces_reply_ranges)
    {
        run.progress.speech_hints = Hints::Open(0);
        carry_data(
            run,
            DataToShell::ReplySpeech {
                run: run.id,
                spoken: true,
            },
            effects,
        );
    } else {
        run.progress.speech_hints = Hints::Off;
    }
}

fn stop_hints(run: &mut Run, effects: &mut Vec<Effect>) {
    if matches!(
        std::mem::replace(&mut run.progress.speech_hints, Hints::Off),
        Hints::Open(_)
    ) {
        carry_data(
            run,
            DataToShell::ReplySpeech {
                run: run.id,
                spoken: false,
            },
            effects,
        );
    }
}

fn segment_hint(run: &mut Run, segment: SegmentId, effects: &mut Vec<Effect>) {
    let Hints::Open(previous) = run.progress.speech_hints else {
        return;
    };
    if let Some(end) = run
        .reply
        .as_ref()
        .and_then(|reply| reply.reply_end(segment))
        && let Ok(text_end) = u32::try_from(end)
        && previous < text_end
        && end <= run.progress.delivered_bytes
    {
        run.progress.speech_hints = Hints::Open(text_end);
        carry_data(
            run,
            DataToShell::ReplySegment {
                run: run.id,
                segment,
                text_end,
            },
            effects,
        );
    } else {
        stop_hints(run, effects);
    }
}

pub(super) fn unsegmented_hint(run: &mut Run, start: usize, effects: &mut Vec<Effect>) {
    let Hints::Open(previous) = run.progress.speech_hints else {
        return;
    };
    if let (Ok(text_start), Ok(text_end)) = (
        u32::try_from(start),
        u32::try_from(run.progress.delivered_bytes),
    ) && previous <= text_start
        && text_start < text_end
    {
        run.progress.speech_hints = Hints::Open(text_end);
        carry_data(
            run,
            DataToShell::ReplyUnsegmented {
                run: run.id,
                text_start,
                text_end,
            },
            effects,
        );
    } else {
        stop_hints(run, effects);
    }
}

pub(super) fn carry_data(run: &mut Run, frame: DataToShell, effects: &mut Vec<Effect>) {
    if let Some(behind) = run.held.back_mut() {
        behind.push(frame);
    } else {
        effects.push(Effect::Data(frame));
    }
}

/// Carries out a run's speech. Frames for the shell wait behind a pending step like the run's
/// text, so the shell sees them in the engine's order.
pub(super) fn carry(run: &mut Run, out: Vec<Speech>, effects: &mut Vec<Effect>) {
    let id = run.id;
    let rate = run.reply.as_ref().map_or(0, Reply::rate);
    for speech in out {
        match &speech {
            Speech::Queued {
                segment,
                step: None,
                ..
            } => segment_hint(run, *segment, effects),
            Speech::Speak { segment, .. } => narration(run, "sentence", Some(*segment)),
            Speech::Revoke { .. } => stop_hints(run, effects),
            #[cfg(draw_replay)]
            Speech::Pcm(pcm) => {
                if let (Some(samples), Some(receipt)) = (
                    pcm.last,
                    crate::connections::model::text_observation::Observation::drawing(),
                ) {
                    receipt.mark_speech(id, pcm.segment, samples, rate);
                }
            }
            _ => {}
        }
        match speech_effect(id, rate, speech, effects) {
            Effect::Data(frame) => carry_data(run, frame, effects),
            effect => effects.push(effect),
        }
    }
    if matches!(run.progress.speech_hints, Hints::Open(_))
        && !run
            .reply
            .as_ref()
            .is_some_and(Reply::announces_reply_ranges)
    {
        stop_hints(run, effects);
    }
}

pub(super) fn speech_effect(
    id: RunId,
    rate: u32,
    speech: Speech,
    effects: &mut Vec<Effect>,
) -> Effect {
    match speech {
        Speech::Queued {
            segment,
            step,
            start,
            output_generation,
        } => Effect::Data(DataToShell::SegmentQueued {
            run: id,
            segment,
            step,
            start,
            output_generation,
        }),
        Speech::Pcm(pcm) => Effect::Data(DataToShell::SpeechPcm(pcm)),
        Speech::DecisionTaken(key) => Effect::Control(ControlToShell::SpeechDecisionTaken(key)),
        Speech::Speak {
            segment,
            text,
            language,
        } => Effect::Speak {
            run: id,
            segment,
            rate,
            text: text.into(),
            language,
        },
        Speech::Credit(samples) => Effect::Credit { run: id, samples },
        Speech::Cancel => Effect::CancelSpeech { run: id },
        Speech::Revoke { tell_shell } => {
            effects.push(Effect::RevokeSpeech { run: id });
            if tell_shell {
                effects.push(Effect::Control(ControlToShell::SpeechRevoked { run: id }));
            }
            Effect::ArmQuiet {
                run: id,
                after: QUIET_TIMEOUT,
            }
        }
        Speech::Arm { epoch } => Effect::ArmDrain {
            run: id,
            epoch,
            after: DRAIN_STALL,
        },
    }
}
