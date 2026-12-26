//! The local settings audition borrows the speech path, not a conversation or provider run.

use std::time::Duration;

use kumochi_protocol::message::{
    ControlToShell, DataToShell, RunId, SpokenLanguage, VoicePreviewAction, VoicePreviewState,
};

use crate::voice::reply::{Reply, ReportMode, Revoker};

use super::speech::{report, speech_effect};
use super::{Coordinator, Effect, Input, Stale, Synthesized};

const PREVIEW_LIMIT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Preview {
    last_request: u32,
    active: Option<Active>,
}

struct Active {
    request: u32,
    run: RunId,
    reply: Reply,
    unavailable: bool,
    stopped: bool,
}

impl Coordinator {
    pub(crate) fn preview_request(
        &mut self,
        request: u32,
        action: VoicePreviewAction,
        sentence: Option<(String, SpokenLanguage)>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if action == VoicePreviewAction::Stop {
            if let Some(active) = self
                .preview
                .active
                .as_mut()
                .filter(|p| p.request == request && !p.reply.revoked())
            {
                active.stopped = true;
                let run = active.run;
                self.revoke_preview(run, &mut effects);
            }
            return effects;
        }
        if request <= self.preview.last_request {
            return effects;
        }
        self.preview.last_request = request;
        let output = self
            .output
            .filter(|(_, _, mode)| *mode == ReportMode::Queued);
        let (Some((rate, generation, mode)), Some((sentence, language))) = (output, sentence)
        else {
            return vec![status(request, VoicePreviewState::Unavailable)];
        };
        if self.current.occupied()
            || !self.ending.is_empty()
            || self.preview_busy()
            || self.erasing.is_some()
        {
            return vec![status(request, VoicePreviewState::Unavailable)];
        }
        let Some(next) = self.last_run.0.checked_add(1) else {
            return vec![status(request, VoicePreviewState::Unavailable)];
        };
        let run = RunId(next);
        self.last_run = run;
        let mut reply = Reply::new(run, language, rate, generation, mode);
        let mut speech = Vec::new();
        reply.text(&sentence, &mut speech);
        reply.close(&mut speech);
        self.preview.active = Some(Active {
            request,
            run,
            reply,
            unavailable: false,
            stopped: false,
        });
        effects.push(status(request, VoicePreviewState::Started(run)));
        effects.push(Effect::ArmDeadline {
            run,
            after: PREVIEW_LIMIT,
        });
        for event in speech {
            let effect = speech_effect(run, rate, event, &mut effects);
            effects.push(effect);
        }
        effects
    }

    pub(crate) fn has_preview(&self, run: RunId) -> bool {
        self.preview
            .active
            .as_ref()
            .is_some_and(|active| active.run == run)
    }

    pub(super) fn preview_busy(&self) -> bool {
        self.preview.active.is_some()
    }

    pub(super) fn preview_report(
        &mut self,
        run: RunId,
        input: Input,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let active = self
            .preview
            .active
            .as_mut()
            .filter(|p| p.run == run)
            .ok_or(Stale)?;
        if !active.reply.revoked()
            && matches!(
                input,
                Input::Tts {
                    made: Synthesized::Failed { .. },
                    ..
                }
            )
        {
            active.unavailable = true;
        }
        let mut speech = Vec::new();
        if report(&mut active.reply, input, &mut speech)?.is_err() {
            effects.push(Effect::Broken("a preview speech report that can't be true"));
        }
        for event in speech {
            let effect = speech_effect(run, active.reply.rate(), event, effects);
            effects.push(effect);
        }
        if active.reply.is_final() {
            let state = if active.stopped
                || !active.unavailable && !active.reply.revoked() && active.reply.played_entirely()
            {
                VoicePreviewState::Finished
            } else {
                VoicePreviewState::Unavailable
            };
            effects.push(status(active.request, state));
            effects.push(Effect::Data(DataToShell::RunEnd { run }));
            self.preview.active = None;
        }
        Ok(())
    }

    pub(super) fn revoke_preview(&mut self, run: RunId, effects: &mut Vec<Effect>) {
        if let Some(active) = self.preview.active.as_mut().filter(|p| p.run == run) {
            let mut speech = Vec::new();
            active.reply.revoke(Revoker::Brain, &mut speech);
            for event in speech {
                let effect = speech_effect(run, active.reply.rate(), event, effects);
                effects.push(effect);
            }
        }
    }

    pub(super) fn preview_stalled(&self, run: RunId, epoch: u32) -> bool {
        self.preview
            .active
            .as_ref()
            .is_some_and(|p| p.run == run && p.reply.stalled(epoch))
    }

    pub(super) fn preview_lost(&mut self, effects: &mut Vec<Effect>) {
        if let Some(active) = self.preview.active.take() {
            effects.push(Effect::CancelSpeech { run: active.run });
        }
        self.preview.last_request = 0;
    }
}

fn status(request: u32, state: VoicePreviewState) -> Effect {
    Effect::Control(ControlToShell::VoicePreview { request, state })
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{Narration, OutputGeneration, SegmentId, ThreadId};

    use super::*;
    use VoicePreviewAction::{Play, Stop};

    #[test]
    fn voice_preview_reports_virtual_only_output_as_unavailable() {
        use kumochi_protocol::message::SpeechRetirement;

        for (heard, expected) in [
            (0, VoicePreviewState::Unavailable),
            (240, VoicePreviewState::Finished),
        ] {
            let mut core = Coordinator::new(ThreadId(1), ThreadId(1), RunId(0), Vec::new());
            let output = OutputGeneration(1);
            core.register_queued_output(24_000, output, Narration::Plain)
                .unwrap();
            core.preview_request(1, Play, Some(("Hello.".into(), SpokenLanguage::English)));
            let (run, segment) = (RunId(1), SegmentId(0));
            for made in [Synthesized::Audio(vec![5; 240]), Synthesized::Done] {
                core.handle(Input::Tts { run, segment, made }).unwrap();
            }
            let finished = core
                .handle(Input::SpeechRetired(SpeechRetirement {
                    run,
                    output,
                    segment,
                    retired: 240,
                    heard,
                    final_segment: true,
                }))
                .unwrap();
            assert!(
                matches!(
                    finished.as_slice(),
                    [Effect::Control(ControlToShell::VoicePreview { request: 1, state }),
                    Effect::Data(DataToShell::RunEnd { run: RunId(1) })] if *state == expected
                ),
                "{finished:?}"
            );
        }
    }

    #[test]
    fn voice_preview_is_a_single_use_audio_owner_that_stops_without_storing_a_turn() {
        let mut core = Coordinator::new(ThreadId(1), ThreadId(1), RunId(8), Vec::new());
        let preview = || {
            let sentence = "This is a short voice sample.".to_owned();
            Some((sentence, SpokenLanguage::English))
        };
        assert!(matches!(
            core.preview_request(1, Play, preview()).as_slice(),
            [Effect::Control(ControlToShell::VoicePreview {
                request: 1,
                state: VoicePreviewState::Unavailable
            })]
        ));
        core.register_queued_output(24_000, OutputGeneration(1), Narration::Plain)
            .unwrap();
        assert_eq!(core.preview_request(1, Play, preview()).len(), 0);
        let effects = core.preview_request(2, Play, preview());
        assert!(matches!(
            effects.first(),
            Some(Effect::Control(ControlToShell::VoicePreview {
                request: 2,
                state: VoicePreviewState::Started(RunId(9))
            }))
        ));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Speak {
                run: RunId(9),
                segment: SegmentId(0),
                rate: 24_000,
                ..
            }
        )));
        assert!(effects.iter().all(|effect| matches!(
            effect,
            Effect::Speak { .. }
                | Effect::Credit { .. }
                | Effect::ArmDrain { .. }
                | Effect::ArmDeadline { .. }
                | Effect::Data(DataToShell::SegmentQueued { .. })
                | Effect::Control(ControlToShell::VoicePreview { .. })
        )));
        assert!(core.current_run().is_none());
        assert_eq!(core.preview_request(1, Stop, None).len(), 0);
        assert!(
            core.preview_request(2, Stop, None)
                .iter()
                .any(|effect| matches!(
                    effect,
                    Effect::Control(ControlToShell::SpeechRevoked { run: RunId(9) })
                ))
        );
        assert_eq!(core.preview_request(2, Stop, None).len(), 0);
        let late = core
            .handle(Input::Tts {
                run: RunId(9),
                segment: SegmentId(0),
                made: Synthesized::Audio(vec![5; 240]),
            })
            .unwrap();
        assert!(
            !late
                .iter()
                .any(|effect| matches!(effect, Effect::Data(DataToShell::SpeechPcm(_))))
        );
        let quiet = core
            .handle(Input::SpeechStopped {
                run: RunId(9),
                cursor: None,
            })
            .unwrap();
        assert!(quiet.iter().any(|effect| matches!(
            effect,
            Effect::Control(ControlToShell::VoicePreview {
                request: 2,
                state: VoicePreviewState::Finished
            })
        )));
        assert!(
            quiet.iter().any(|effect| matches!(
                effect,
                Effect::Data(DataToShell::RunEnd { run: RunId(9) })
            ))
        );
        assert_eq!(core.preview_request(2, Play, preview()).len(), 0);
    }
}
