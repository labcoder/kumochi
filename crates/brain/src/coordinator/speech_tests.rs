//! A spoken run through the coordinator: draining to `Done`, the stall timer, revokes and the
//! quiet barrier.

use std::collections::BTreeSet;

use kumochi_protocol::message::{
    ControlToShell, Cursor, DataToShell, Narration, OutputGeneration, Phase, RunId, SegmentId,
    SpeechDecision, SpeechDispatch, SpeechPcm, SpeechRetirement, SpokenLanguage, StepRef,
};

use super::{
    Coordinator, Effect, Input, R, Stale, StoreOp, T, admit, end_run, engine, fresh, run_end,
    spoken, state, text,
};
use crate::coordinator::{DRAIN_STALL, QUIET_TIMEOUT, Synthesized};
use crate::engines::{Finish, TurnEvent};
use crate::store::{Interruption, RunEnd};
use crate::voice::reply::ReportMode;

const RATE: u32 = 24_000;
/// 20 s at 24 kHz.
const WINDOW: u64 = 480_000;
const SEG: SegmentId = SegmentId(0);

#[test]
fn queued_registration_reports_only_an_installed_tuple() {
    let mut core = fresh();
    let output = OutputGeneration(7);
    assert_eq!(
        core.register_queued_output(32_000, output, Narration::Plain),
        Ok(vec![])
    );
    assert_eq!(core.output, Some((32_000, output, ReportMode::Queued)));
    core.handle(Input::AudioOutputUnavailable { generation: output })
        .unwrap();
    assert_eq!(
        core.register_queued_output(RATE, output, Narration::Plain),
        Err(Stale)
    );
    assert_eq!(core.output, None);
}

fn say(core: &mut Coordinator, delta: &str) -> Vec<Effect> {
    core.handle(engine(
        super::engine_key(core, R),
        TurnEvent::TextDelta(delta.to_owned()),
    ))
    .expect("current")
}

fn finish(core: &mut Coordinator) -> Vec<Effect> {
    core.handle(engine(
        super::engine_key(core, R),
        TurnEvent::Finished(Finish::Completed),
    ))
    .expect("current")
}

fn tts(made: Synthesized) -> Input {
    Input::Tts {
        run: R,
        segment: SEG,
        made,
    }
}

fn pcm(seq: u32, samples: usize, last: Option<u32>) -> Effect {
    Effect::Data(DataToShell::SpeechPcm(SpeechPcm {
        run: R,
        segment: SEG,
        output_generation: OutputGeneration(1),
        seq,
        samples: vec![3; samples],
        last,
    }))
}

fn arm(epoch: u32) -> Effect {
    Effect::ArmDrain {
        run: R,
        epoch,
        after: DRAIN_STALL,
    }
}

fn written() -> Effect {
    Effect::Data(DataToShell::ReplyWritten { run: R })
}

fn quiet_wait() -> Effect {
    Effect::ArmQuiet {
        run: R,
        after: QUIET_TIMEOUT,
    }
}

fn stopped(cursor: Option<Cursor>) -> Input {
    Input::SpeechStopped { run: R, cursor }
}

fn heard(sample: u32, text: usize) -> Effect {
    Effect::Store(StoreOp::Heard {
        run: R,
        heard: crate::voice::reply::Heard {
            segment: SEG,
            sample,
            text,
        },
    })
}

fn dispatch(segment: u32) -> SpeechDispatch {
    SpeechDispatch {
        run: R,
        output: OutputGeneration(1),
        segment: SegmentId(segment),
    }
}

pub(super) fn queued() -> Coordinator {
    let mut core = fresh();
    core.register_queued_output(RATE, OutputGeneration(1), Narration::Conducted)
        .unwrap();
    core.handle(Input::SpokenReplies {
        language: Some(SpokenLanguage::English),
    })
    .unwrap();
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .unwrap();
    admit(&mut core, R);
    core
}

/// A run whose reply so far is `delta`, with the effects that delta had.
pub(crate) fn speaking(delta: &str) -> (Coordinator, Vec<Effect>) {
    let mut core = queued();
    let effects = say(&mut core, delta);
    (core, effects)
}

fn reply_frames(effects: Vec<Effect>) -> Vec<DataToShell> {
    effects
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Data(
                frame @ (DataToShell::AssistantText { .. }
                | DataToShell::ReplySpeech { .. }
                | DataToShell::ReplySegment { .. }
                | DataToShell::SegmentQueued { .. }),
            ) => Some(frame),
            _ => None,
        })
        .collect()
}

const START_HINT: DataToShell = DataToShell::ReplySpeech {
    run: R,
    spoken: true,
};
const STOP_HINT: DataToShell = DataToShell::ReplySpeech {
    run: R,
    spoken: false,
};

fn range_hint(segment: u32, text_end: u32) -> DataToShell {
    DataToShell::ReplySegment {
        run: R,
        segment: SegmentId(segment),
        text_end,
    }
}

#[test]
fn speech_hints_order_multibyte_text_and_a_held_paragraph_before_its_segment() {
    let mut core = queued();
    let first = reply_frames(say(&mut core, "Élan. "));
    assert_eq!(
        first,
        [
            START_HINT,
            DataToShell::AssistantText {
                run: R,
                delta: "Élan. ".into()
            },
            range_hint(0, 6),
            DataToShell::SegmentQueued {
                run: R,
                segment: SegmentId(0),
                step: None,
                start: kumochi_protocol::message::SegmentStart::Plain,
                output_generation: OutputGeneration(1),
            },
        ],
    );
    core.handle(engine(super::engine_key(&core, R), TurnEvent::TextClosed))
        .unwrap();
    core.current(R).unwrap().held.push_back(Vec::new());
    assert_eq!(reply_frames(say(&mut core, "Après.\n")), []);
    assert_eq!(
        core.current(R).unwrap().held.pop_front().unwrap(),
        [
            DataToShell::AssistantText {
                run: R,
                delta: "\n\nAprès.\n".into()
            },
            range_hint(1, 16),
            DataToShell::SegmentQueued {
                run: R,
                segment: SegmentId(1),
                step: None,
                start: kumochi_protocol::message::SegmentStart::Plain,
                output_generation: OutputGeneration(1),
            },
        ],
    );
}

#[test]
fn a_first_sentence_that_no_voice_could_start_releases_text_before_retirement() {
    let mut core = queued();
    say(&mut core, "First. ");
    let effects = core
        .handle(tts(Synthesized::Failed { run: false }))
        .unwrap();
    assert!(effects.contains(&pcm(0, 0, Some(0))));
    assert_eq!(reply_frames(effects), [STOP_HINT]);
    assert!(say(&mut core, "Later. ").iter().any(|effect| matches!(
        effect,
        Effect::Speak {
            segment: SegmentId(1),
            ..
        }
    )));
}

#[test]
fn run_synthesis_failure_ends_hints_without_dropping_the_audio_final() {
    let mut core = queued();
    say(&mut core, "First. ");
    core.handle(tts(Synthesized::Audio(vec![3; 5]))).unwrap();
    let effects = core.handle(tts(Synthesized::Failed { run: true })).unwrap();
    assert!(effects.contains(&pcm(1, 0, Some(5))));
    assert_eq!(reply_frames(effects), [STOP_HINT]);
    assert_eq!(
        reply_frames(say(&mut core, "Later. ")),
        [DataToShell::AssistantText {
            run: R,
            delta: "Later. ".into()
        }],
    );
}

#[test]
fn reaching_the_segment_cap_ends_hints_after_the_last_queued_range() {
    let mut core = queued();
    let body = "Hi. ".repeat(256);
    let frames = reply_frames(say(&mut core, &body));
    assert_eq!(frames.len(), 515);
    assert_eq!(frames[0], START_HINT);
    assert_eq!(
        frames[1],
        DataToShell::AssistantText {
            run: R,
            delta: body.into()
        }
    );
    assert_eq!(frames[512], range_hint(255, 1023));
    assert_eq!(frames[514], STOP_HINT);
    assert_eq!(
        reply_frames(say(&mut core, "Hi. ")),
        [DataToShell::AssistantText {
            run: R,
            delta: "Hi. ".into()
        }],
    );
}

#[test]
fn a_withdrawn_delivered_prefix_keeps_live_ranges_but_not_the_stored_heard_point() {
    for delivered in [false, true] {
        let mut core = queued();
        let prefix = "A long older answer.";
        let key = super::engine_key(&core, R);
        if delivered {
            say(&mut core, prefix);
            core.handle(engine(key, TurnEvent::TextClosed)).unwrap();
        } else {
            core.current(R).unwrap().unstored.accept(prefix);
        }
        let mut effects = Vec::new();
        let none = BTreeSet::new();
        core.rebuild(key, &none, &none, &mut effects);
        let build = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Store(StoreOp::BuildContext(build)) => Some(build.key),
                _ => None,
            })
            .expect("retry build");
        core.handle(super::built(R, build.attempt, &[T])).unwrap();

        let segment = u32::from(delivered);
        let frames = reply_frames(say(&mut core, "Néw. "));
        assert!(frames.contains(&range_hint(segment, if delivered { 27 } else { 5 })));
        if delivered {
            core.handle(tts(Synthesized::Done)).unwrap();
            core.handle(Input::SpeechRetired(SpeechRetirement {
                run: R,
                output: OutputGeneration(1),
                segment: SEG,
                retired: 0,
                heard: 0,
                final_segment: true,
            }))
            .unwrap();
        }
        for made in [Synthesized::Audio(vec![3; 5]), Synthesized::Done] {
            core.handle(Input::Tts {
                run: R,
                segment: SegmentId(segment),
                made,
            })
            .unwrap();
        }
        core.handle(Input::SpeechRetired(SpeechRetirement {
            run: R,
            output: OutputGeneration(1),
            segment: SegmentId(segment),
            retired: 5,
            heard: 5,
            final_segment: true,
        }))
        .unwrap();
        let finished = finish(&mut core);
        assert_eq!(
            finished.iter().find_map(|effect| match effect {
                Effect::Store(StoreOp::EndRun {
                    text: Some(text), ..
                }) => Some(&**text),
                _ => None,
            }),
            Some(if delivered { "\n\nNéw. " } else { "Néw. " }),
            "delivered={delivered}: {finished:?}",
        );
        let settled = core.handle(Input::RunStored { run: R }).unwrap();
        let writes: Vec<_> = settled
            .into_iter()
            .filter(|effect| matches!(effect, Effect::Store(StoreOp::Heard { .. })))
            .collect();
        if delivered {
            assert_eq!(writes, []);
        } else {
            assert_eq!(writes, [heard(5, 5)]);
        }
    }
}

fn queue_drawing(core: &mut Coordinator, index: u32) {
    core.current(R).unwrap().reply.as_mut().unwrap().say(
        StepRef {
            scene: super::S,
            index,
        },
        "line",
        &mut Vec::new(),
    );
}

#[test]
fn a_prepared_step_waits_out_drain_and_only_its_own_allow_releases_it() {
    for end in ["allow", "stop", "speech", "output", "lost"] {
        let mut core = queued();
        queue_drawing(&mut core, 0);
        queue_drawing(&mut core, 1);
        core.handle(Input::SpeechDecision(dispatch(0), SpeechDecision::Allow))
            .unwrap();
        core.handle(tts(Synthesized::Audio(vec![3; 240]))).unwrap();
        let closing = finish(&mut core);
        assert!(closing.contains(&written()));
        let arming = closing
            .into_iter()
            .find_map(|effect| match effect {
                Effect::ArmDrain { epoch, .. } => Some(epoch),
                _ => None,
            })
            .unwrap();
        let made = core.handle(tts(Synthesized::Done)).unwrap();
        let key = dispatch(1);
        assert!(made.contains(&Effect::PrepareSpeech(key, RATE, "line".into())));
        assert_eq!(
            core.handle(Input::DrainTimeout {
                run: R,
                epoch: arming
            }),
            Err(Stale)
        );
        if end == "allow" {
            let allowed = core
                .handle(Input::SpeechDecision(key, SpeechDecision::Allow))
                .unwrap();
            assert!(allowed.contains(&Effect::ReleaseSpeech(key)));
            assert!(allowed.iter().any(|e| matches!(e, Effect::ArmDrain { .. })));
            continue;
        }
        let cancelled = match end {
            "stop" => core.handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            }),
            "speech" => core.handle(Input::StopSpeech { run: R }),
            "output" => {
                core.register_queued_output(RATE, OutputGeneration(2), Narration::Conducted)
            }
            _ => core.handle(Input::ShellLost),
        }
        .unwrap();
        assert!(
            cancelled.contains(&Effect::RevokeSpeech { run: R }),
            "{end}"
        );
        if let Ok(late) = core.handle(Input::SpeechDecision(key, SpeechDecision::Allow)) {
            assert!(
                !late
                    .iter()
                    .any(|e| matches!(e, Effect::ReleaseSpeech(_) | Effect::Speak { .. }))
            );
        }
    }
}

#[test]
fn closed_queued_reply_ignores_old_drain_until_its_speech_decision() {
    let mut core = queued();
    say(&mut core, "Plain. ");
    queue_drawing(&mut core, 1);
    assert_eq!(finish(&mut core), [arm(1), written()]);
    let after_plain = core.handle(tts(Synthesized::Done)).unwrap();
    assert!(after_plain.contains(&pcm(0, 0, Some(0))));
    assert!(
        after_plain
            .iter()
            .all(|effect| !matches!(effect, Effect::Speak { .. }))
    );
    assert_eq!(
        core.handle(Input::DrainTimeout { run: R, epoch: 1 }),
        Err(Stale)
    );
    assert_eq!(
        core.handle(Input::DrainTimeout { run: R, epoch: 2 }),
        Err(Stale)
    );
    let key = dispatch(1);
    let allowed = core
        .handle(Input::SpeechDecision(key, SpeechDecision::Allow))
        .unwrap();
    assert_eq!(
        allowed
            .iter()
            .filter(|effect| matches!(
                effect,
                Effect::Speak {
                    segment: SegmentId(1),
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(
        allowed
            .iter()
            .any(|effect| matches!(effect, Effect::ArmDrain { .. }))
    );
    assert_eq!(
        core.handle(Input::SpeechDecision(key, SpeechDecision::Allow)),
        Ok(vec![Effect::Control(ControlToShell::SpeechDecisionTaken(
            key
        ))])
    );
}

#[test]
fn revoke_acknowledges_a_latched_decision() {
    let mut core = queued();
    say(&mut core, "Plain. ");
    queue_drawing(&mut core, 1);
    let taken = Effect::Control(ControlToShell::SpeechDecisionTaken(dispatch(1)));
    let latched = core
        .handle(Input::SpeechDecision(dispatch(1), SpeechDecision::Allow))
        .unwrap();
    assert!(
        latched
            .iter()
            .all(|effect| *effect != taken && !matches!(effect, Effect::Speak { .. })),
        "segment 0 is still speaking, so the Allow only latches"
    );
    let stopped = core
        .handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .unwrap();
    assert_eq!(stopped.iter().filter(|effect| **effect == taken).count(), 1);
}

#[test]
fn a_decision_for_a_released_run_of_this_connection_is_acknowledged() {
    let mut core = queued();
    queue_drawing(&mut core, 0);
    assert_eq!(finish(&mut core), [written()]);
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .unwrap();
    core.handle(stopped(None)).unwrap();
    assert!(
        core.handle(Input::RunStored { run: R })
            .unwrap()
            .contains(&run_end(R))
    );
    assert_eq!(core.ending_runs(), 0);
    let decide = |key| Input::SpeechDecision(key, SpeechDecision::Allow);
    assert_eq!(
        core.handle(decide(dispatch(0))),
        Ok(vec![Effect::Control(ControlToShell::SpeechDecisionTaken(
            dispatch(0)
        ))])
    );
    for unknown in [
        SpeechDispatch {
            run: RunId(R.0 + 1),
            ..dispatch(0)
        },
        SpeechDispatch {
            output: OutputGeneration(2),
            ..dispatch(0)
        },
        SpeechDispatch {
            segment: SegmentId(kumochi_protocol::message::MAX_SEGMENTS_PER_RUN),
            ..dispatch(0)
        },
    ] {
        assert_eq!(core.handle(decide(unknown)), Err(Stale));
    }
    core.begin_session();
    assert_eq!(core.handle(decide(dispatch(0))), Err(Stale));
}

#[test]
fn a_late_decision_for_a_released_run_on_a_plain_output_stays_stale() {
    let mut core = fresh();
    core.register_queued_output(RATE, OutputGeneration(1), Narration::Plain)
        .unwrap();
    core.handle(Input::SpokenReplies {
        language: Some(SpokenLanguage::English),
    })
    .unwrap();
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .unwrap();
    admit(&mut core, R);
    queue_drawing(&mut core, 0);
    finish(&mut core);
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .unwrap();
    core.handle(stopped(None)).unwrap();
    core.handle(Input::RunStored { run: R }).unwrap();
    assert_eq!(core.ending_runs(), 0);
    assert_eq!(
        core.handle(Input::SpeechDecision(dispatch(0), SpeechDecision::Allow)),
        Err(Stale),
        "only a conducted output owes a late receipt"
    );
}

#[test]
fn discarded_closed_head_enters_the_next_wait_then_completes() {
    let mut core = queued();
    queue_drawing(&mut core, 0);
    queue_drawing(&mut core, 1);
    assert_eq!(finish(&mut core), [written()]);
    let discard = |segment| Input::SpeechDecision(dispatch(segment), SpeechDecision::Discard);
    assert_eq!(
        core.handle(discard(0)).unwrap(),
        [
            Effect::Control(ControlToShell::SpeechDecisionTaken(dispatch(0))),
            pcm(0, 0, Some(0))
        ]
    );
    let last = core.handle(discard(1)).unwrap();
    assert!(
        last.iter()
            .any(|effect| matches!(effect, Effect::ArmDrain { .. }))
    );
    for segment in [0, 1] {
        let effects = core
            .handle(Input::SpeechRetired(SpeechRetirement {
                run: R,
                output: OutputGeneration(1),
                segment: SegmentId(segment),
                retired: 0,
                heard: 0,
                final_segment: true,
            }))
            .unwrap();
        assert_eq!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Store(StoreOp::EndRun { .. }))),
            segment == 1
        );
    }
    assert!(
        core.handle(Input::RunStored { run: R })
            .unwrap()
            .contains(&run_end(R))
    );
}

#[test]
fn stop_replacement_and_session_loss_invalidate_closed_eligibility() {
    for end in 0..3 {
        let (replaced, lost) = (end == 1, end == 2);
        let mut core = queued();
        queue_drawing(&mut core, 0);
        assert_eq!(finish(&mut core), [written()]);
        let ending = match end {
            0 => core.handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            }),
            1 => core.register_queued_output(RATE, OutputGeneration(2), Narration::Conducted),
            _ => core.handle(Input::ShellLost),
        }
        .unwrap();
        assert!(
            ending
                .iter()
                .any(|effect| matches!(effect, Effect::RevokeSpeech { run: R }))
        );
        assert_eq!(
            core.handle(Input::DrainTimeout { run: R, epoch: 1 }),
            Err(Stale)
        );
        let effects = core.handle(Input::SpeechDecision(dispatch(0), SpeechDecision::Allow));
        if let Ok(effects) = effects {
            assert!(
                effects.iter().all(|effect| !matches!(
                    effect,
                    Effect::Speak { .. } | Effect::ArmDrain { .. }
                ))
            );
        }
        if !lost {
            let quiet = core.handle(stopped(None)).unwrap();
            assert_eq!(
                quiet
                    .iter()
                    .any(|effect| matches!(effect, Effect::Store(StoreOp::EndRun { .. }))),
                replaced
            );
        }
        let stored = core.handle(Input::RunStored { run: R }).unwrap();
        assert_eq!(stored.contains(&run_end(R)), !lost);
        assert_eq!(core.ending_runs(), 0);
    }
}

/// Forty samples into the only segment.
const CUT: Option<Cursor> = Some(Cursor {
    segment: SEG,
    sample: 40,
});

/// A draining run the shell stopped, whose `EndRun` and its `failed(store)` retry are both
/// asked for.
fn stopped_then_failed() -> Coordinator {
    let mut core = draining();
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    core.handle(Input::StoreFailed { run: R }).expect("retried");
    core
}

/// "Hello there. " spoken, its 100 samples sent and its final chunk out, the producer finished.
fn draining() -> Coordinator {
    let mut core = spoken();
    say(&mut core, "Hello there. ");
    finish(&mut core);
    core.handle(tts(Synthesized::Audio(vec![3; 100])))
        .expect("current");
    core.handle(tts(Synthesized::Done)).expect("current");
    core
}

#[test]
fn scene_failure_keeps_queued_history_open_through_the_worker_final() {
    for (reported_early, receipt_first) in
        [(true, false), (true, true), (false, false), (false, true)]
    {
        let mut core = queued();
        let scene = super::S;
        let mut effects = Vec::new();
        core.current(R).unwrap().reply.as_mut().unwrap().say(
            StepRef { scene, index: 0 },
            "One.",
            &mut Vec::new(),
        );
        core.handle(Input::SpeechDecision(dispatch(0), SpeechDecision::Allow))
            .unwrap();
        for _ in 0..5 {
            core.handle(tts(Synthesized::Audio(vec![3; 2_400])))
                .unwrap();
        }
        let partial = SpeechRetirement {
            run: R,
            output: OutputGeneration(1),
            segment: SEG,
            retired: 6_000,
            heard: 6_000,
            final_segment: false,
        };
        if reported_early {
            core.handle(Input::SpeechRetired(partial)).unwrap();
        }
        core.step_failed(R, scene, &mut effects);
        assert!(effects.contains(&pcm(5, 0, Some(12_000))));
        let final_receipt = Input::SpeechRetired(SpeechRetirement {
            retired: 12_000,
            heard: 12_000,
            final_segment: true,
            ..partial
        });
        if receipt_first {
            core.handle(final_receipt).unwrap();
            assert!(
                finish(&mut core)
                    .iter()
                    .any(|effect| matches!(effect, Effect::Store(StoreOp::EndRun { .. })))
            );
        } else {
            finish(&mut core);
            assert_eq!(core.handle(Input::RunStored { run: R }), Err(Stale));
            assert!(
                core.handle(final_receipt)
                    .unwrap()
                    .iter()
                    .any(|effect| matches!(effect, Effect::Store(StoreOp::EndRun { .. })))
            );
        }
        let saved = core.handle(Input::RunStored { run: R }).unwrap();
        assert!(saved.contains(&heard(12_000, 0)), "{saved:?}");
    }
}

fn text_closed(core: &mut Coordinator) -> Vec<Effect> {
    core.handle(engine(super::engine_key(core, R), TurnEvent::TextClosed))
        .expect("current")
}

/// The effects that queue and speak run R's plain segment `n` of `text` with a whole window.
fn spoken_segment(n: u32, text: &str) -> Vec<Effect> {
    vec![
        Effect::Data(DataToShell::SegmentQueued {
            run: R,
            segment: SegmentId(n),
            step: None,
            start: kumochi_protocol::message::SegmentStart::Plain,
            output_generation: OutputGeneration(1),
        }),
        Effect::Speak {
            run: R,
            segment: SegmentId(n),
            rate: RATE,
            text: text.into(),
            language: SpokenLanguage::English,
        },
        Effect::Credit {
            run: R,
            samples: WINDOW,
        },
    ]
}

#[test]
fn a_closed_text_item_speaks_its_tail_before_the_next_step_s_say() {
    let mut core = super::spoken();
    assert_eq!(
        say(&mut core, "I'll draw it."),
        vec![state(R, T, Phase::Answering), text("I'll draw it.")]
    );
    assert_eq!(text_closed(&mut core), spoken_segment(0, "I'll draw it."));
    let mut out = Vec::new();
    core.current(R).unwrap().reply.as_mut().unwrap().say(
        StepRef {
            scene: super::S,
            index: 0,
        },
        "Look here.",
        &mut out,
    );
    assert_eq!(
        out.first(),
        Some(&crate::voice::reply::Speech::Queued {
            segment: SegmentId(1),
            step: Some(StepRef {
                scene: super::S,
                index: 0,
            }),
            start: kumochi_protocol::message::SegmentStart::Speech,
            output_generation: OutputGeneration(1),
        }),
        "the say comes after the preamble"
    );
}

#[test]
fn a_tool_start_inside_a_text_item_splits_nothing() {
    let mut core = super::spoken();
    say(&mut core, "3.");
    assert_eq!(
        core.handle_without_work(engine(
            super::engine_key(&core, R),
            TurnEvent::ToolCallStarted {
                call: crate::engines::CallId::new("look").expect("ASCII"),
                name: crate::engines::ToolName::Unknown,
            },
        )),
        Ok(Vec::new())
    );
    assert_eq!(say(&mut core, "5"), vec![text("5")]);
    assert_eq!(text_closed(&mut core), spoken_segment(0, "3.5"));
}

#[test]
fn a_spoken_answer_ends_done_only_after_its_last_segment_played() {
    let mut core = spoken();
    assert_eq!(
        say(&mut core, "Hello there. "),
        vec![
            state(R, T, Phase::Answering),
            text("Hello there. "),
            Effect::Data(DataToShell::SegmentQueued {
                run: R,
                segment: SEG,
                step: None,
                start: kumochi_protocol::message::SegmentStart::Plain,
                output_generation: kumochi_protocol::message::OutputGeneration(1),
            }),
            Effect::Speak {
                run: R,
                segment: SEG,
                rate: RATE,
                text: "Hello there.".into(),
                language: SpokenLanguage::English,
            },
            Effect::Credit {
                run: R,
                samples: WINDOW,
            },
        ]
    );
    assert_eq!(
        finish(&mut core),
        vec![arm(1), written()],
        "draining, not done"
    );
    assert_eq!(
        core.handle(tts(Synthesized::Audio(vec![3; 100]))),
        Ok(vec![pcm(0, 100, None), arm(2)])
    );
    assert_eq!(
        core.handle(tts(Synthesized::Done)),
        Ok(vec![pcm(1, 0, Some(100)), arm(3)]),
        "the final chunk alone doesn't end the run"
    );
    assert_eq!(
        core.handle(Input::SpeechProgress {
            run: R,
            segment: SEG,
            sample: 60,
        }),
        Ok(vec![arm(4)])
    );
    assert_eq!(
        core.handle(Input::SegmentPlayed {
            run: R,
            segment: SEG,
            samples: 100,
        }),
        Ok(vec![end_run(Some("Hello there. "), None, RunEnd::Done)])
    );
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![heard(100, 12), state(R, T, Phase::Done), run_end(R)]),
        "all of the spoken \"Hello there.\" was heard"
    );
}

#[test]
fn the_heard_point_is_stored_before_the_job_its_run_starts() {
    let mut core = draining();
    assert_eq!(
        core.handle(Input::SignedIn { generation: 1 }),
        Ok(Vec::new())
    );
    core.handle(Input::SegmentPlayed {
        run: R,
        segment: SEG,
        samples: 100,
    })
    .expect("current");
    let effects = core.handle(Input::RunStored { run: R }).expect("ending");
    assert_eq!(effects.first(), Some(&heard(100, 12)));
    assert!(
        matches!(effects.get(1), Some(Effect::Store(StoreOp::ReadJob(_)))),
        "the title job's read follows the point: {effects:?}"
    );
}

#[test]
fn a_spoken_run_with_nothing_to_say_ends_at_once() {
    let mut core = spoken();
    assert_eq!(finish(&mut core), vec![end_run(None, None, RunEnd::Done)]);
}

#[test]
fn without_spoken_replies_or_an_output_device_a_run_stays_text() {
    for (language, output) in [(None, true), (Some(SpokenLanguage::English), false)] {
        let mut core = fresh();
        core.handle(Input::SpokenReplies { language })
            .expect("never stale");
        if output {
            core.handle(Input::AudioOutput {
                rate: RATE,
                generation: OutputGeneration(1),
            })
            .expect("never stale");
        }
        core.handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "hi".into(),
        })
        .expect("a turn is never stale");
        admit(&mut core, R);
        assert_eq!(
            say(&mut core, "Hello there. "),
            vec![state(R, T, Phase::Answering), text("Hello there. ")]
        );
        assert_eq!(
            finish(&mut core),
            vec![end_run(Some("Hello there. "), None, RunEnd::Done)]
        );
    }
}

#[test]
fn a_drain_stall_revokes_the_speech_and_tells_the_end_once_stored_and_quiet() {
    let mut core = draining();
    assert_eq!(
        core.handle(Input::DrainTimeout { run: R, epoch: 2 }),
        Err(Stale),
        "only the latest timer counts"
    );
    let stopped_run = RunEnd::Interrupted(Interruption::Stop);
    assert_eq!(
        core.handle(Input::DrainTimeout { run: R, epoch: 3 }),
        Ok(vec![
            Effect::RevokeSpeech { run: R },
            Effect::Control(ControlToShell::SpeechRevoked { run: R }),
            quiet_wait(),
            Effect::CancelEngine { run: R },
            Effect::Revoke { run: R },
            end_run(Some("Hello there. "), None, stopped_run),
        ])
    );
    assert_eq!(
        core.handle(tts(Synthesized::Audio(vec![3; 50]))),
        Ok(Vec::new()),
        "no audio goes out after the revoke"
    );
    assert_eq!(core.handle(Input::RunStored { run: R }), Ok(Vec::new()));
    assert_eq!(
        core.handle(stopped(CUT)),
        Ok(vec![
            heard(40, 0),
            state(R, T, Phase::Interrupted),
            run_end(R)
        ]),
        "cut mid-segment, so the heard text ends where that segment starts"
    );
    assert_eq!(core.ending_runs(), 0);
    assert_eq!(core.handle(Input::QuietTimeout { run: R }), Err(Stale));
}

#[test]
fn a_shell_stop_while_draining_is_told_once_quiet_and_stored_in_either_order() {
    for quiet_first in [true, false] {
        let mut core = draining();
        assert_eq!(
            core.handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            }),
            Ok(vec![
                Effect::RevokeSpeech { run: R },
                quiet_wait(),
                Effect::CancelEngine { run: R },
                Effect::Revoke { run: R },
                end_run(
                    Some("Hello there. "),
                    Some(Vec::new()),
                    RunEnd::Interrupted(Interruption::Stop)
                ),
            ]),
            "the shell is already stopping, so it isn't told to"
        );
        let told = vec![state(R, T, Phase::Interrupted), run_end(R)];
        if quiet_first {
            assert_eq!(core.handle(stopped(None)), Ok(Vec::new()));
            assert_eq!(core.handle(Input::RunStored { run: R }), Ok(told));
        } else {
            assert_eq!(core.handle(Input::RunStored { run: R }), Ok(Vec::new()));
            assert_eq!(core.handle(stopped(None)), Ok(told));
        }
        assert_eq!(core.ending_runs(), 0);
    }
}

/// Mutation: tell it at any ending of the engine.
#[test]
fn an_answer_that_fails_is_never_told_written() {
    let mut core = spoken();
    say(&mut core, "Hello there. ");
    let mut effects = core
        .handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(crate::engines::EngineFailure::Provider)),
        ))
        .expect("current");
    effects.extend(core.handle(stopped(None)).expect("quiet"));
    effects.extend(core.handle(Input::RunStored { run: R }).expect("stored"));
    assert!(effects.contains(&run_end(R)), "{effects:?}");
    assert!(!effects.contains(&written()), "{effects:?}");
}

/// Mutation: tell it whatever a pending delete holds back.
#[test]
fn a_reply_isnt_told_written_while_a_delete_holds_back_its_step() {
    let mut core = spoken();
    say(&mut core, "Hello there. ");
    core.drawing_held.push((
        T,
        DataToShell::SceneStepCommit {
            run: R,
            scene: super::S,
            index: 0,
            step: match kumochi_scene::parse_record(br#"{"step":{"id":"held","put":[]}}"#) {
                Ok(kumochi_scene::Record::Step(step)) => step,
                other => panic!("a step: {other:?}"),
            },
            speech: None,
        },
        None,
    ));
    assert_eq!(finish(&mut core), [arm(1)]);
}

/// Mutations: end the run as its own `Stop` does; refuse a run still being written.
#[test]
fn a_stop_of_only_the_speech_leaves_the_run_to_end_done() {
    let stop = || Input::StopSpeech { run: R };
    let mut core = draining();
    let revoked = vec![Effect::RevokeSpeech { run: R }, quiet_wait()];
    assert_eq!(core.handle(stop()), Ok(revoked.clone()));
    assert_eq!(core.handle(stop()), Ok(Vec::new()), "a repeat is a no-op");
    assert_eq!(core.current_run(), Some(R), "it waits for the shell");
    assert_eq!(
        core.handle(stopped(CUT)),
        Ok(vec![end_run(Some("Hello there. "), None, RunEnd::Done)])
    );
    assert_eq!(core.handle(stop()), Err(Stale), "its speech is over");
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![heard(40, 0), state(R, T, Phase::Done), run_end(R)])
    );

    let mut core = spoken();
    say(&mut core, "One. ");
    assert_eq!(core.handle(stop()), Ok(revoked));
    assert_eq!(say(&mut core, "Two. "), [text("Two. ")], "written unspoken");
    finish(&mut core);
    assert_eq!(
        core.handle(stopped(None)),
        Ok(vec![end_run(Some("One. Two. "), None, RunEnd::Done)])
    );
}

/// The second Esc: a run whose speech alone was stopped still ends as stopped.
#[test]
fn a_stop_after_the_speech_stopped_still_stops_the_run() {
    let mut core = draining();
    core.handle(Input::StopSpeech { run: R }).expect("current");
    let stopped = core
        .handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .expect("current");
    let end = RunEnd::Interrupted(Interruption::Stop);
    let end = Effect::Store(StoreOp::EndRun {
        screen: None,
        thread: T,
        run: R,
        text: Some("Hello there. ".into()),
        revealed: Some(Vec::new()),
        clear: None,
        end,
    });
    assert!(stopped.contains(&end), "{stopped:?}");
}

#[test]
fn a_scene_stop_while_draining_is_a_shell_stop_too() {
    let mut core = draining();
    let cuts = kumochi_protocol::message::SceneCuts::new(Vec::new()).expect("no cuts");
    assert_eq!(
        core.handle(Input::StopScenes { run: R, cuts }),
        Ok(vec![
            Effect::RevokeSpeech { run: R },
            quiet_wait(),
            Effect::CancelEngine { run: R },
            Effect::Revoke { run: R },
            end_run(
                Some("Hello there. "),
                None,
                RunEnd::Interrupted(Interruption::Stop)
            ),
        ]),
        "the shell is already stopping, so it isn't told to"
    );
}

#[test]
fn a_shell_that_never_goes_quiet_loses_its_connection() {
    let mut core = draining();
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    assert_eq!(
        core.handle(Input::QuietTimeout { run: R }),
        Ok(vec![Effect::Broken("speech never went quiet")])
    );
    core.handle(stopped(None))
        .expect("the late answer still counts");
    assert_eq!(core.handle(Input::QuietTimeout { run: R }), Err(Stale));
}

#[test]
fn a_second_quiet_answer_changes_nothing_and_an_impossible_report_breaks_the_shell() {
    let mut core = draining();
    assert_eq!(
        core.handle(stopped(None)),
        Err(Stale),
        "nothing was revoked"
    );
    assert_eq!(
        core.handle(Input::SegmentPlayed {
            run: R,
            segment: SEG,
            samples: 101,
        }),
        Ok(vec![Effect::Broken("a speech report that can't be true")])
    );
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    core.handle(stopped(None)).expect("the first answer");
    assert_eq!(
        core.handle(stopped(None)),
        Err(Stale),
        "a Stop that crossed a revoke is answered twice"
    );
}

#[test]
fn a_device_change_stops_the_speech_and_the_run_ends_done_once_the_shell_is_quiet() {
    let mut core = spoken();
    say(&mut core, "One. ");
    assert_eq!(
        core.handle(Input::AudioOutput {
            rate: 48_000,
            generation: OutputGeneration(2),
        }),
        Ok(vec![
            Effect::RevokeSpeech { run: R },
            Effect::Control(ControlToShell::SpeechRevoked { run: R }),
            quiet_wait(),
        ])
    );
    assert_eq!(
        say(&mut core, "Two. "),
        vec![text("Two. ")],
        "a revoked reply speaks and credits nothing more"
    );
    assert_eq!(finish(&mut core), [written()], "it waits for the shell");
    assert_eq!(
        core.handle(stopped(None)),
        Ok(vec![end_run(Some("One. Two. "), None, RunEnd::Done)])
    );
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![state(R, T, Phase::Done), run_end(R)])
    );
}

#[test]
fn withdrawing_the_output_stops_its_speech_and_leaves_later_runs_without_a_device() {
    let mut core = spoken();
    say(&mut core, "One. ");
    let withdrawn = Input::AudioOutputUnavailable {
        generation: OutputGeneration(1),
    };
    assert_eq!(
        core.handle(withdrawn),
        Ok(vec![
            Effect::RevokeSpeech { run: R },
            Effect::Control(ControlToShell::SpeechRevoked { run: R }),
            quiet_wait(),
        ])
    );
    assert_eq!(core.output, None, "no later run makes a reply");
    assert_eq!(
        core.handle(Input::AudioOutputUnavailable {
            generation: OutputGeneration(1),
        }),
        Ok(Vec::new()),
        "a repeat is a no-op"
    );
    assert_eq!(finish(&mut core), [written()], "it waits for the shell");
    assert_eq!(
        core.handle(stopped(None)),
        Ok(vec![end_run(Some("One. "), None, RunEnd::Done)])
    );
}

#[test]
fn removing_a_runs_voice_stops_its_speech_and_keeps_its_text() {
    let mut core = spoken();
    say(&mut core, "One. ");
    let removed = |run| Input::VoiceRemoved { run };
    assert_eq!(core.handle(removed(RunId(R.0 + 1))), Err(Stale));
    assert_eq!(
        core.handle(removed(R)),
        Ok(vec![
            Effect::RevokeSpeech { run: R },
            Effect::Control(ControlToShell::SpeechRevoked { run: R }),
            quiet_wait(),
        ])
    );
    assert_eq!(
        core.handle(removed(R)),
        Ok(Vec::new()),
        "a repeat is a no-op"
    );
    assert_eq!(say(&mut core, "Two. "), vec![text("Two. ")]);
    assert_eq!(finish(&mut core), [written()], "it waits for the shell");
    assert_eq!(
        core.handle(stopped(None)),
        Ok(vec![end_run(Some("One. Two. "), None, RunEnd::Done)])
    );
}

#[test]
fn only_a_strictly_newer_generation_announces_after_a_withdrawal() {
    let mut core = super::fresh();
    let withdrawn = Input::AudioOutputUnavailable {
        generation: OutputGeneration(2),
    };
    let announce = |generation| Input::AudioOutput {
        rate: RATE,
        generation: OutputGeneration(generation),
    };
    assert_eq!(core.handle(announce(2)), Ok(Vec::new()));
    assert_eq!(core.handle(withdrawn), Ok(Vec::new()));
    for stale in [2, 1] {
        assert_eq!(core.handle(announce(stale)), Ok(Vec::new()));
        assert_eq!(core.output, None, "generation {stale} stays withdrawn");
    }
    assert_eq!(core.handle(announce(3)), Ok(Vec::new()));
    assert_eq!(
        core.output,
        Some((RATE, OutputGeneration(3), ReportMode::Legacy))
    );
}

#[test]
fn withdrawing_another_generation_changes_nothing() {
    let mut core = spoken();
    say(&mut core, "One. ");
    assert_eq!(
        core.handle(Input::AudioOutputUnavailable {
            generation: OutputGeneration(2),
        }),
        Ok(Vec::new())
    );
    assert_eq!(
        core.output,
        Some((RATE, OutputGeneration(1), ReportMode::Legacy))
    );
}

#[test]
fn a_new_turn_while_draining_revokes_the_old_speech_and_starts_at_once() {
    let mut core = draining();
    let effects = core
        .handle(Input::Turn {
            turn: 2,
            thread: Some(T),
            text: "next".into(),
        })
        .expect("a turn is never stale");
    let next = RunId(11);
    assert_eq!(
        effects,
        vec![
            Effect::RevokeSpeech { run: R },
            Effect::Control(ControlToShell::SpeechRevoked { run: R }),
            quiet_wait(),
            Effect::CancelEngine { run: R },
            Effect::Revoke { run: R },
            end_run(
                Some("Hello there. "),
                None,
                RunEnd::Interrupted(Interruption::Replaced)
            ),
            Effect::Store(StoreOp::BeginTurn {
                thread: T,
                title: None,
                app: None,
                run: next,
                text: "next".into(),
                written: true,
                screen: None,
                local_default: crate::config::DefaultIntent::Unknown,
                local: Err(crate::coordinator::model_unavailable()),
                audience: crate::coordinator::Audience::Any,
                replaced: Some(kumochi_protocol::message::WorkingTask { thread: T, run: R }),
                generation: None,
            }),
            Effect::Control(ControlToShell::RunState {
                run: next,
                thread: T,
                phase: Phase::Thinking,
                error: None,
                origin: Some(kumochi_protocol::message::RunOrigin::Typed { turn: 2 }),
            }),
            Effect::ArmDeadline {
                run: next,
                after: crate::coordinator::WALL_CLOCK,
            },
        ]
    );
}

#[test]
fn a_shell_lost_while_waiting_for_quiet_lets_the_run_go_untold() {
    let mut core = draining();
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    assert_eq!(core.handle(Input::RunStored { run: R }), Ok(Vec::new()));
    core.handle(Input::SpeechProgress {
        run: R,
        segment: SEG,
        sample: 40,
    })
    .expect("current");
    assert_eq!(
        core.handle(Input::ShellLost),
        Ok(vec![heard(40, 0)]),
        "the point played before the loss is kept, though nobody is told"
    );
    assert_eq!(core.ending_runs(), 0);
}

#[test]
fn a_store_failure_while_quieting_is_told_once_as_failed() {
    let mut core = draining();
    core.handle(Input::Stop {
        run: R,
        revealed: Vec::new(),
    })
    .expect("current");
    assert_eq!(
        core.handle(Input::StoreFailed { run: R }),
        Ok(vec![Effect::Store(StoreOp::EndRun {
            screen: None,
            thread: T,
            run: R,
            text: None,
            revealed: Some(Vec::new()),
            clear: None,
            end: RunEnd::Failed(crate::store::Failure::Store),
        })])
    );
    core.handle(stopped(None)).expect("quiet");
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![state(R, T, Phase::Failed), run_end(R)])
    );
}

#[test]
fn a_run_whose_store_write_failed_stores_no_heard_point() {
    let mut core = stopped_then_failed();
    assert_eq!(core.handle(stopped(CUT)), Ok(Vec::new()));
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![state(R, T, Phase::Failed), run_end(R)]),
        "the committed row may lack the heard text"
    );
}

#[test]
fn an_abandoned_run_stores_no_heard_point_and_ignores_late_reports() {
    let mut core = stopped_then_failed();
    assert_eq!(
        core.handle(Input::StoreFailed { run: R }),
        Ok(vec![state(R, T, Phase::Failed), run_end(R)]),
        "the retry failed too, so the run is given up and told at once"
    );
    assert_eq!(core.ending_runs(), 0);
    assert_eq!(core.handle(stopped(CUT)), Err(Stale));
    assert_eq!(core.handle(Input::QuietTimeout { run: R }), Err(Stale));
}

#[test]
fn a_deleted_runs_late_reports_store_no_heard_point() {
    for (failed, stored, lost) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (false, false, true),
    ] {
        let mut core = draining();
        core.handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .expect("current");
        if failed {
            core.handle(Input::StoreFailed { run: R })
                .expect("quieting outcome failed");
        }
        if stored {
            core.handle(Input::RunStored { run: R })
                .expect("stored while still quieting");
        }
        if lost {
            core.handle(Input::ShellLost).expect("lost while quieting");
        }
        assert_eq!(core.ending_runs(), 1);
        core.handle(Input::Delete {
            thread: T,
            after_turns: 1,
            resend: false,
        })
        .expect("asked");
        let mut expected = vec![
            Effect::Control(ControlToShell::ThreadDeleted {
                thread: T,
                outcome: kumochi_protocol::message::Deleted::Removed,
                last_run: Some(R),
            }),
            Effect::Data(DataToShell::EventsChanged {
                thread: kumochi_protocol::message::ThreadId(1),
            }),
        ];
        if !lost {
            expected.push(run_end(R));
        }
        assert_eq!(
            core.handle(Input::Deleted {
                thread: T,
                outcome: kumochi_protocol::message::Deleted::Removed,
                last_run: None,
            }),
            Ok(expected)
        );
        assert_eq!(core.handle(stopped(CUT)), Err(Stale));
        assert_eq!(core.handle(Input::RunStored { run: R }), Err(Stale));
        assert_eq!(core.handle(Input::StoreFailed { run: R }), Err(Stale));
        assert_eq!(core.ending_runs(), 0);
    }
}

#[test]
fn speech_effects_and_inputs_show_no_text_or_audio() {
    let marker = "SENTINEL-7b2";
    let speak = Effect::Speak {
        run: R,
        segment: SEG,
        rate: RATE,
        text: marker.into(),
        language: SpokenLanguage::English,
    };
    let audio = tts(Synthesized::Audio(vec![12_345; 3]));
    for shown in [format!("{speak:?}"), format!("{audio:?}")] {
        crate::test_support::assert_no_preview(&shown, marker);
        assert!(!shown.contains("12345"), "{shown}");
        assert!(
            !shown
                .as_bytes()
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "{shown}"
        );
    }
}

/// A spoken `ChatGPT` run from a hold with a screen picture, on a conducted pair, sent.
fn pictured_hold_reply() -> Coordinator {
    use super::routes::{built_for, choice, held, jpeg, key, pictured};
    use crate::context::{Geometry, Screen};
    use crate::coordinator::{PictureRoutes, SendKey};
    use kumochi_protocol::message::ConnectionKind::ChatGpt;

    let model = choice(ChatGpt, "m");
    let (mut core, hold) = held(
        vec![Input::Engines(ChatGpt, pictured(7, &["m"]))],
        model.clone(),
        Some(T),
    );
    core.register_queued_output(RATE, OutputGeneration(1), Narration::Conducted)
        .unwrap();
    core.handle(Input::SpokenReplies {
        language: Some(SpokenLanguage::English),
    })
    .unwrap();
    core.set_pictures(PictureRoutes::new(true, false));
    core.submit_hold(
        hold,
        "words".into(),
        Some(Screen::Picture(jpeg(), None, Geometry::FIXTURE)),
    )
    .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    core.handle(built_for(key(), &model)).unwrap();
    let lease = core
        .handle_with_screen_grant(Input::SendReady {
            key: SendKey::Build(key()),
            hold: None,
        })
        .unwrap()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Grant(lease) => Some(lease),
            _ => None,
        })
        .expect("the pictured round entered write admission");
    assert!(core.picture_grant(lease).is_some());
    core.handle(Input::SendSettled { lease }).unwrap();
    let current = core.current(R).unwrap();
    assert!(current.hold.is_some() && current.pictured && current.reply.is_some());
    core
}

#[test]
fn a_pictured_hold_s_plain_reply_speaks_each_sentence_as_it_streams_and_logs_no_text() {
    let queued = |effects: &[Effect]| -> Vec<u32> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Data(DataToShell::SegmentQueued { segment, .. }) => Some(segment.0),
                _ => None,
            })
            .collect()
    };
    let spoken = |effects: &[Effect]| -> Vec<(u32, String)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Speak { segment, text, .. } => Some((segment.0, text.to_string())),
                _ => None,
            })
            .collect()
    };
    let captured = crate::test_support::Captured::default();
    let capturing = captured.install();
    let mut core = pictured_hold_reply();

    say(&mut core, "");
    assert!(
        !captured.text().contains(" narration "),
        "an empty delta sends no text"
    );
    let first = say(&mut core, "The Moon is round.");
    assert!(first.contains(&text("The Moon is round.")), "{first:?}");
    assert_eq!(
        queued(&first),
        Vec::<u32>::new(),
        "a mark waits for the next character"
    );
    let second = say(&mut core, " It orbits Earth.");
    assert_eq!(
        queued(&second),
        [0],
        "the first sentence is cut as the next text streams"
    );
    assert_eq!(spoken(&second), [(0, "The Moon is round.".to_owned())]);
    assert_eq!(queued(&say(&mut core, " It has craters.")), [1]);
    assert_eq!(
        queued(&text_closed(&mut core)),
        [2],
        "the closed text item queues the tail, not the run's end"
    );
    drop(capturing);

    let log = captured.text();
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains(" narration "))
        .collect();
    let expected = [
        r#"kind="text""#,
        r#"kind="sentence" segment=0"#,
        r#"kind="closed""#,
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, kind) in lines.iter().zip(expected) {
        assert!(line.contains("run=10") && line.ends_with(kind), "{line}");
    }
    for private in ["Moon", "orbits", "craters", "words"] {
        assert!(!log.contains(private), "{private}");
    }
}
