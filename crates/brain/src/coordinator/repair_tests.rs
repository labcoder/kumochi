use kumochi_protocol::message::{
    ConnectionKind, DataToShell, DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause,
    OutputGeneration, SegmentId, Tool, Work,
};

use super::*;
use crate::engines::EngineFailure;
use crate::store::EventKind;
use crate::voice::reply::{Reply, ReportMode};

fn event(core: &mut Coordinator, event: TurnEvent) -> Vec<Effect> {
    core.handle(engine(super::super::engine_key(core, R), event))
        .expect("active stream")
}

fn phrase(core: &mut Coordinator, phrase: &str) -> Vec<Effect> {
    let mut effects = event(core, TurnEvent::TextDelta(phrase.to_owned()));
    effects.extend(event(core, TurnEvent::TextClosed));
    effects
}

fn synthesised(core: &mut Coordinator, segment: u32) -> Vec<Effect> {
    core.handle(Input::Tts {
        run: R,
        segment: SegmentId(segment),
        made: crate::coordinator::Synthesized::Done,
    })
    .expect("fake synthesis completed")
}

fn output(effects: &[Effect]) -> (String, Vec<&str>) {
    let shown = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Data(DataToShell::AssistantText { delta, .. }) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    let said = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Speak { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    (shown, said)
}

fn round(effects: &[Effect]) -> &RoundItems {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(StoreOp::RoundItems(round)) => Some(round),
            _ => None,
        })
        .expect("round write")
}

fn next_offering(core: &mut Coordinator, round: u32, sources: &[ThreadId]) {
    let effects = core
        .handle(Input::RoundStored { run: R, round })
        .expect("round ack");
    let [Effect::Store(StoreOp::BuildContext(build))] = effects.as_slice() else {
        panic!("build next round");
    };
    assert!(starts_round(
        &core.handle(offering(build.key, sources)).expect("build"),
        round + 1
    ));
}

#[test]
fn repair_turn_speaks_and_shows_the_reply_and_stores_the_repair_as_a_note() {
    let mut core = probing(&[T]);
    core.current.live_mut().expect("run").reply = Some(Reply::new(
        R,
        kumochi_protocol::message::SpokenLanguage::English,
        24_000,
        OutputGeneration(1),
        ReportMode::Legacy,
    ));
    let first = phrase(&mut core, "I will check it.");
    assert_eq!(
        output(&first),
        ("I will check it.".into(), vec!["I will check it."])
    );
    assert_eq!(output(&synthesised(&mut core, 0)).1.len(), 0);
    play(&mut core, probe(1, r#"{"word":"a"}"#));
    let ack = commits(&mut core);
    core.handle(ack).expect("stored");
    next_offering(&mut core, 1, &[T]);

    let clean = phrase(&mut core, "The first check worked.");
    assert_eq!(
        output(&clean),
        (
            "\n\nThe first check worked.".into(),
            vec!["\n\nThe first check worked."]
        )
    );
    assert_eq!(output(&synthesised(&mut core, 1)).1.len(), 0);
    play(&mut core, called(2));
    play(&mut core, probe(3, r#"{"word":"b"}"#));
    let ack = commits(&mut core);
    let mixed = core.handle(ack).expect("stored mixed results");
    assert_eq!(
        round(&mixed).calls,
        [
            (id(2), ToolOutput::Error(ToolError::Unknown)),
            (id(3), probed("b")),
        ]
    );
    next_offering(&mut core, 2, &[T]);

    assert_eq!(phrase(&mut core, "I need to fix it."), Vec::new());
    let [start, ready] = probe(4, r#"{"word":"c"}"#);
    assert_eq!(
        event(&mut core, start),
        [
            Effect::Data(DataToShell::Work {
                run: R,
                work: Work::Note("I need to fix it.".into()),
            }),
            Effect::Data(DataToShell::Work {
                run: R,
                work: Work::CallStarted {
                    call: 3,
                    tool: Tool::Other
                },
            }),
        ]
    );
    assert_eq!(event(&mut core, ready), []);
    assert_eq!(
        phrase(&mut core, "I'll check again."),
        [Effect::Data(DataToShell::Work {
            run: R,
            work: Work::Note("\n\nI'll check again.".into()),
        })]
    );
    let ack = commits(&mut core);
    let retry = core.handle(ack).expect("stored retry");
    assert_eq!(output(&retry), (String::new(), Vec::new()));
    let note = round(&retry).text.as_ref().expect("stored note");
    assert_eq!(&**note, "");
    assert_eq!(
        note.events()
            .iter()
            .map(|row| (row.kind, row.text))
            .collect::<Vec<_>>(),
        [
            (EventKind::Note, Some("I need to fix it.")),
            (EventKind::ToolCall, None),
            (EventKind::Note, Some("\n\nI'll check again.")),
        ],
        "the call stays where it was heard, between the notes"
    );
    next_offering(&mut core, 3, &[T]);

    let closing = phrase(&mut core, "The deadline is Friday.");
    assert_eq!(
        output(&closing),
        (
            "\n\nThe deadline is Friday.".into(),
            vec!["\n\nThe deadline is Friday."]
        )
    );
}

fn after_error(mut core: Coordinator) -> Coordinator {
    play(&mut core, called(1));
    assert_eq!(
        round(&core.handle(completed(&core)).expect("failed tool")).calls,
        [(id(1), ToolOutput::Error(ToolError::Unknown))]
    );
    next(&mut core, 1);
    core
}

#[test]
fn a_whole_later_key_refusal_keeps_its_cause_in_either_order() {
    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use crate::connections::model::error::RejectionOrigin::Whole;
    use crate::coordinator::{RefusedKey, SendKey};
    use kumochi_protocol::Secret;
    use zeroize::Zeroizing;

    for key_first in [true, false] {
        let mut core = admitted_key_round(vec![T]);
        let grant = |core: &mut Coordinator| {
            let key = super::super::engine_key(core, R);
            core.handle(Input::SendReady {
                key: SendKey::Build(key),
                hold: None,
            })
            .unwrap();
            key
        };
        grant(&mut core);
        let mut core = after_error(core);
        let key = grant(&mut core);
        assert_eq!(key.round, 2);
        let told = Input::KeyRefused(RefusedKey(
            ConnectionTag(41),
            Some((SendKey::Build(key), Whole)),
        ));
        let mut error =
            ProviderFailure::answered(401, Secret::new(Zeroizing::new(Vec::new()))).unwrap();
        error.origin = Whole;
        let post = engine(
            key,
            TurnEvent::Finished(Finish::Failed(EngineFailure::Anthropic(
                Anthropic::Provider(error),
            ))),
        );
        let (first, last) = if key_first {
            (told, post)
        } else {
            (post, told)
        };
        let effects = core.handle(first).unwrap();
        let expected = RunEnd::Failed(Failure::Connection(HistoryFailure {
            cause: HistoryFailureCause::AnthropicKeyRejected,
            delivery: DeliveryProof::Unproven,
        }));
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Store(StoreOp::EndRun {end, ..}) if *end == expected)),
            "{effects:?}"
        );
        if key_first {
            assert_eq!(core.handle(last), Err(crate::coordinator::Stale));
        } else {
            assert_eq!(core.handle(last), Ok(Vec::new()));
        }
    }
}

#[test]
fn no_retry_releases_answers_with_their_paragraphs_and_speech() {
    let marks = crate::test_support::Captured::default();
    let _capturing = marks.install();
    let mut core = after_error(probing(&[T]));
    core.current.live_mut().expect("run").reply = Some(Reply::new(
        R,
        kumochi_protocol::message::SpokenLanguage::English,
        24_000,
        OutputGeneration(1),
        ReportMode::Legacy,
    ));
    assert_eq!(phrase(&mut core, "The file is locked."), Vec::new());
    assert_eq!(phrase(&mut core, "Ask the owner."), Vec::new());
    let mut effects = core.handle(completed(&core)).expect("final response");
    effects.extend(synthesised(&mut core, 0));
    assert_eq!(
        output(&effects),
        (
            "The file is locked.\n\nAsk the owner.".into(),
            vec!["The file is locked.", "\n\nAsk the owner."],
        )
    );
    assert_eq!(marks.text().matches(r#"kind="text""#).count(), 1);
}

#[test]
fn a_repair_opening_can_select_a_mood_only_when_released_as_reply() {
    use kumochi_protocol::message::ReplyMood;

    let hint = Effect::Data(DataToShell::ReplyMood {
        run: R,
        mood: ReplyMood::Excited,
    });
    let mut answer = after_error(probing(&[T]));
    assert_eq!(phrase(&mut answer, "Congratulations!"), []);
    assert!(answer.handle(completed(&answer)).unwrap().contains(&hint));

    let mut note = after_error(probing(&[T]));
    assert_eq!(phrase(&mut note, "Congratulations!"), []);
    let [start, ready] = probe(2, "{}");
    let out = event(&mut note, start);
    assert!(out.iter().any(|effect| matches!(
        effect, Effect::Data(DataToShell::Work { work: Work::Note(text), .. })
            if text.as_str() == "Congratulations!"
    )));
    assert!(!out.contains(&hint));
    assert!(!event(&mut note, ready).contains(&hint));
}

#[test]
fn a_leading_close_in_a_held_reply_finishes_the_earlier_speech_tail() {
    let mut core = probing(&[T]);
    core.current.live_mut().expect("run").reply = Some(Reply::new(
        R,
        kumochi_protocol::message::SpokenLanguage::English,
        24_000,
        OutputGeneration(1),
        ReportMode::Legacy,
    ));
    assert_eq!(
        output(&event(
            &mut core,
            TurnEvent::TextDelta("Earlier reply".into())
        )),
        ("Earlier reply".into(), Vec::new())
    );
    let mut core = after_error(core);
    assert_eq!(event(&mut core, TurnEvent::TextClosed).len(), 0);
    assert_eq!(phrase(&mut core, "The closing answer.").len(), 0);

    let mut effects = core.handle(completed(&core)).expect("final response");
    effects.extend(synthesised(&mut core, 0));
    assert_eq!(
        output(&effects),
        (
            "\n\nThe closing answer.".into(),
            vec!["Earlier reply", "\n\nThe closing answer."]
        )
    );
}

#[test]
fn a_draw_say_alone_does_not_make_a_rejection_a_partial_answer() {
    for stored in [false, true] {
        let mut core = probing(&[T]);
        core.current
            .live_mut()
            .expect("run")
            .unstored
            .narrate("I'll mark it.", Some("draw"));
        if stored {
            core = after_error(core);
        }
        let key = crate::coordinator::SendKey::Build(super::super::engine_key(&core, R));
        core.handle(Input::SendReady { key, hold: None })
            .expect("grant");
        let effects = event(
            &mut core,
            TurnEvent::Finished(Finish::Failed(EngineFailure::Access(Some(
                ErrorKey::SessionEnded.into(),
            )))),
        );
        let (text, end) = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Store(StoreOp::EndRun { text, end, .. }) => Some((text, end)),
                _ => None,
            })
            .expect("stored failure");
        assert_eq!(*end, RunEnd::Failed(Failure::Engine));
        assert_eq!(text.as_deref(), (!stored).then_some("I'll mark it."));
    }
}

#[test]
fn deleting_a_source_withdraws_its_work_at_both_drawing_waits_and_on_live_arrival() {
    fn drawing_wait(core: &mut Coordinator, key: BuildKey) {
        let output = core.drawing.hold_reply_text(key, "queued text");
        assert_eq!(output.effects, []);
    }

    for wait in ["live", "drawing", "step-ack"] {
        let mut core = probing(&[T]);
        play(&mut core, called(1));
        core.handle(completed(&core)).expect("store the error");
        next_offering(&mut core, 1, &[T, B]);
        let key = super::super::engine_key(&core, R);
        let note = "Held repair note.";
        let mut effects = Vec::new();
        if wait == "live" {
            assert_eq!(phrase(&mut core, note), []);
        } else {
            if wait == "step-ack" {
                core.current(R).expect("run").held.push_back(Vec::new());
            } else {
                drawing_wait(&mut core, key);
            }
            core.work(key, Work::Note(note.into()), &mut effects);
            assert_eq!(effects, []);
        }
        core.handle(Input::Delete {
            thread: B,
            after_turns: 1,
            resend: false,
        })
        .expect("delete accepted");
        let effects = match wait {
            "live" => {
                let [start, _] = probe(2, "{}");
                event(&mut core, start)
            }
            "drawing" => {
                let queued = core
                    .drawing
                    .held_reply(key)
                    .find_map(|held| match held {
                        crate::drawing::HeldReply::Work(work) => Some(work.clone()),
                        crate::drawing::HeldReply::Text(_, _) => None,
                    })
                    .expect("note entered drawing queue");
                core.release_work(key, queued, &mut effects);
                core.drawing_closed(R, crate::drawing::Loss::Drop, &mut effects);
                effects
            }
            "step-ack" => {
                core.current(R).expect("run").steps = 1;
                core.handle(super::super::ack(0, "step"))
                    .expect("step stored")
            }
            _ => unreachable!(),
        };
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Data(DataToShell::Work { .. }))),
            "wait={wait:?}"
        );
        let ended = core
            .handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            })
            .expect("stop");
        let stored = ended
            .iter()
            .find_map(|effect| match effect {
                Effect::Store(StoreOp::EndRun { text, .. }) => Some(text.as_ref()),
                _ => None,
            })
            .expect("run is stored");
        assert!(stored.is_none_or(|text| {
            text.events()
                .iter()
                .all(|event| event.kind != EventKind::Note)
        }));
    }
}

#[test]
fn deleting_a_source_withdraws_work_from_a_step_not_yet_issued() {
    let mut core = probing(&[T, B]);
    let key = super::super::engine_key(&core, R);
    super::super::draw_step(&mut core, R, "first").expect("first write");
    phrase(&mut core, "Keep reply.");
    let mut effects = Vec::new();
    core.work(key, Work::Note("Withdraw work.".into()), &mut effects);
    assert_eq!(effects, []);
    assert_eq!(
        super::super::draw_step(&mut core, R, "next"),
        Ok(Vec::new())
    );
    core.handle(Input::Delete {
        thread: B,
        after_turns: 1,
        resend: false,
    })
    .expect("delete");
    let effects = core
        .handle(super::super::ack(0, "first"))
        .expect("scene assigned");
    let rows = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(StoreOp::CommitStep {
                text: Some(text),
                index: 1,
                ..
            }) => Some(text.events()),
            _ => None,
        })
        .expect("second step keeps its reply");
    assert_eq!(
        rows.iter()
            .map(|row| (row.kind, row.text))
            .collect::<Vec<_>>(),
        [(EventKind::AssistantText, Some("Keep reply.")),]
    );
}

#[test]
fn deleting_a_carried_source_before_key_failure_discards_its_private_work() {
    for queued in [false, true] {
        let mut core = admitted_key_round(vec![T, B]);
        let first = super::super::engine_key(&core, R);
        assert!(
            core.handle(Input::SendReady {
                key: crate::coordinator::SendKey::Build(first),
                hold: None,
            })
            .expect("send admitted")
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(_)))
        );
        play(&mut core, called(1));
        core.handle(completed(&core)).expect("store error");
        let effects = core
            .handle(Input::RoundStored { run: R, round: 1 })
            .expect("read next round");
        let [Effect::Store(StoreOp::BuildContext(build))] = effects.as_slice() else {
            panic!("continuation build");
        };
        let key = build.key;
        core.handle(offering(key, &[T, B]))
            .expect("continuation admitted");
        let current = core
            .current(R)
            .expect("continuation")
            .build
            .as_mut()
            .expect("build");
        current.admit(vec![T]);
        if queued {
            let output = core.drawing.hold_reply_text(key, "");
            assert_eq!(output.effects, []);
            let mut effects = Vec::new();
            core.work(key, Work::Note("Retained repair.".into()), &mut effects);
            assert_eq!(effects, []);
        } else {
            assert_eq!(phrase(&mut core, "Retained repair."), []);
        }
        let effects = core
            .handle(Input::Delete {
                thread: B,
                after_turns: 1,
                resend: false,
            })
            .expect("delete");
        assert_eq!(output(&effects), (String::new(), Vec::new()));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Store(StoreOp::EndRun {
                text: None,
                end: RunEnd::Failed(Failure::Engine),
                ..
            })
        )));
    }
}

#[test]
fn a_voided_final_response_drops_held_text_and_its_replacement_still_holds() {
    let mut core = probing(&[T]);
    play(&mut core, called(1));
    core.handle(completed(&core)).expect("store the error");
    next_offering(&mut core, 1, &[T, B]);
    assert_eq!(phrase(&mut core, "Withdrawn answer.").len(), 0);
    core.handle(Input::Delete {
        thread: B,
        after_turns: 1,
        resend: false,
    })
    .expect("delete");
    assert_eq!(
        core.handle(completed(&core))
            .expect("withheld before rebuild"),
        [Effect::CancelEngine { run: R }],
    );
    let effects = core
        .handle(Input::Deleted {
            thread: B,
            outcome: Deleted::Hidden,
            last_run: None,
        })
        .expect("delete stored");
    let Some(Effect::Store(StoreOp::BuildContext(build))) = effects.first() else {
        panic!("replacement build");
    };
    assert_eq!(build.key.round, 2);
    core.handle(offering(build.key, &[T]))
        .expect("replacement admitted");
    assert_eq!(phrase(&mut core, "Replacement answer.").len(), 0);
    let clear = core
        .handle(completed(&core))
        .expect("replacement completed");
    assert_eq!(output(&clear).0, "Replacement answer.");
    assert!(clear.contains(&end_run(Some("Replacement answer."), None, RunEnd::Done)));
}

#[test]
fn inline_compaction_does_not_consume_or_leak_the_repair_hold() {
    use crate::coordinator::{CompactBuilt, JobAsk, SendKey, Unbuilt};
    use crate::store::Generation;
    use kumochi_protocol::message::EventId;

    let mut core = probing(&[T]);
    play(&mut core, called(1));
    core.handle(completed(&core)).expect("store the error");
    let effects = core
        .handle(Input::RoundStored { run: R, round: 1 })
        .expect("round stored");
    let [Effect::Store(StoreOp::BuildContext(build))] = effects.as_slice() else {
        panic!("round two");
    };
    let effects = core
        .handle(Input::ContextBuilt(ContextBuilt {
            key: build.key,
            snapshot: None,
            result: Err(Unbuilt::TooLarge { room: Some(500) }),
        }))
        .expect("build requires compaction");
    let [Effect::Store(StoreOp::CompactContext(compaction))] = effects.as_slice() else {
        panic!("compaction build");
    };
    let key = compaction.key;
    core.handle(Input::CompactBuilt(CompactBuilt {
        key,
        result: Ok(Some((
            JobAsk {
                generation: Generation(1),
                built: Built {
                    left_out: false,
                    request: request(),
                    sources: vec![T],
                },
                covers: Some((EventId(1), EventId(2))),
            },
            100,
        ))),
    }))
    .expect("compaction admitted");
    assert_eq!(
        event(&mut core, TurnEvent::TextDelta("A private summary.".into())).len(),
        0
    );
    let effects = core.handle(completed(&core)).expect("compaction completed");
    assert!(matches!(
        effects.as_slice(),
        [Effect::Store(StoreOp::StoreSummary { .. })]
    ));
    let effects = core
        .handle(Input::SummaryStored {
            owner: SendKey::Build(key),
            applied: true,
        })
        .expect("summary stored");
    let [Effect::Store(StoreOp::BuildContext(build))] = effects.as_slice() else {
        panic!("new answer attempt");
    };
    core.handle(offering(build.key, &[T]))
        .expect("answer admitted");
    assert_eq!(phrase(&mut core, "The closing answer.").len(), 0);
    let effects = core.handle(completed(&core)).expect("answer completed");
    assert_eq!(output(&effects).0, "The closing answer.");
}

#[test]
fn after_an_error_interruption_drops_held_text_but_failures_keep_it_without_speech() {
    const PARTIAL: &str = "Part of the answer.";
    let want = |cause| {
        RunEnd::Failed(Failure::Connection(HistoryFailure {
            cause,
            delivery: DeliveryProof::PartialAnswer,
        }))
    };
    for (exit, expected, note_only) in [
        ("stop", RunEnd::Interrupted(Interruption::Stop), false),
        ("engine", RunEnd::Failed(Failure::Engine), false),
        (
            "stream-auth",
            want(HistoryFailureCause::ChatGptSignIn),
            false,
        ),
        ("session", want(HistoryFailureCause::ChatGptSignIn), false),
        (
            "key",
            want(HistoryFailureCause::AnthropicKeyRejected),
            false,
        ),
        ("session", RunEnd::Failed(Failure::Engine), true),
    ] {
        let core = if exit == "key" {
            admitted_key_round(vec![T])
        } else {
            probing(&[T])
        };
        let mut core = after_error(core);
        core.current.live_mut().expect("run").reply = Some(Reply::new(
            R,
            kumochi_protocol::message::SpokenLanguage::English,
            24_000,
            OutputGeneration(1),
            ReportMode::Legacy,
        ));
        let lease_key = crate::coordinator::SendKey::Build(super::super::engine_key(&core, R));
        core.handle(Input::SendReady {
            key: lease_key,
            hold: None,
        })
        .expect("grant");
        assert_eq!(phrase(&mut core, PARTIAL), Vec::new());
        if note_only {
            play(&mut core, called(2));
        }
        let effects = match exit {
            "stop" => core
                .handle(Input::Stop {
                    run: R,
                    revealed: Vec::new(),
                })
                .expect("stop"),
            "engine" => event(
                &mut core,
                TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(
                    crate::connections::model::error::Failure::Transport,
                ))),
            ),
            "stream-auth" => event(
                &mut core,
                TurnEvent::Finished(Finish::Failed(EngineFailure::Access(Some(
                    ErrorKey::SessionEnded.into(),
                )))),
            ),
            "session" => core
                .handle(Input::Engines(
                    ConnectionKind::ChatGpt,
                    crate::coordinator::Availability::Unavailable(ErrorKey::SessionEnded.into()),
                ))
                .expect("session ended"),
            "key" => core
                .handle(Input::KeyRefused(crate::coordinator::RefusedKey(
                    ConnectionTag(41),
                    Some((
                        lease_key,
                        crate::connections::model::error::RejectionOrigin::AfterUpload,
                    )),
                )))
                .expect("key rejected"),
            _ => unreachable!(),
        };
        let retained = if exit == "stop" || note_only {
            ""
        } else {
            PARTIAL
        };
        assert_eq!(output(&effects), (retained.into(), Vec::new()));
        let (stored, end) = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Store(StoreOp::EndRun { text, end, .. }) => Some((text, end)),
                _ => None,
            })
            .expect("outcome write");
        assert_eq!(*end, expected, "{exit}");
        assert_eq!(stored.as_deref().unwrap_or(""), retained, "{exit}");
    }
}

#[test]
fn held_text_consumes_the_existing_run_budget_without_escaping_to_speech() {
    let mut core = after_error(probing(&[T]));
    let limit = crate::coordinator::MAX_TEXT;
    assert_eq!(
        event(&mut core, TurnEvent::TextDelta("x".repeat(limit))),
        Vec::new()
    );
    let exceeded = event(&mut core, TurnEvent::TextDelta("y".into()));
    assert!(exceeded.iter().any(|effect| matches!(
        effect, Effect::Store(StoreOp::EndRun { end: RunEnd::Failed(Failure::Budget), text: Some(text), .. })
            if text.len() == limit && text.as_bytes()[limit - 1] == b'x'
    )));
    assert_eq!(output(&exceeded).1.len(), 0);
}

const LABELLED: &str = include_str!("../../fixtures/responses/phase.sse");

fn mapped_response(wire: &str) -> (Vec<TurnEvent>, TurnEvent) {
    use crate::connections::model::sse::{Progress, Reader};
    use crate::engines::responses::Round;

    let (mut reader, mut round) = (Reader::default(), Round::default());
    let read = reader.feed(wire.as_bytes(), &mut |sse| round.event(sse));
    assert_eq!(read, Ok(Progress::Completed));
    let end = round.end(read).expect("mapped finish");
    assert_eq!(end, TurnEvent::Finished(Finish::Completed));
    (round.take(), end)
}

fn speaking(mut core: Coordinator) -> Coordinator {
    core.current.live_mut().expect("run").reply = Some(Reply::new(
        R,
        kumochi_protocol::message::SpokenLanguage::English,
        24_000,
        OutputGeneration(1),
        ReportMode::Legacy,
    ));
    core
}

const COMMENTARY: &str = "The label was too long.";

/// Synthetic splice of the checked-in fixtures, not a captured conversation.
fn repair_responses(opening: &str, note: &str) -> (String, String) {
    const CALL: &str = include_str!("../../fixtures/responses/history.sse");
    let (commentary, answer) = LABELLED.split_at(
        LABELLED
            .rfind("event: response.output_item.added")
            .expect("final message opens"),
    );
    let failed_call = CALL
        .replace(r#""name":"search_history""#, r#""name":"probe""#)
        .replace(r#""output_index":0"#, r#""output_index":1"#);
    let (retry, _) = failed_call
        .split_once(r#"data: {"type":"response.completed"}"#)
        .expect("call fixture ends");
    let retry = retry
        .replace(r#""call_id":"history""#, r#""call_id":"retry""#)
        .replace(r#"\"query\""#, r#"\"word\""#);
    let first = commentary.replace(COMMENTARY, opening);
    let repair = commentary.replace(COMMENTARY, note);
    let answer = answer.replace(r#""output_index":1"#, r#""output_index":2"#);
    (
        format!("{first}{failed_call}"),
        format!("{repair}{retry}{answer}"),
    )
}

#[test]
fn responses_replay_keeps_a_failed_calls_retry_note_out_of_chat_and_speech() {
    use crate::test_support::{Captured, SENTINEL, assert_no_preview};

    const OPENING: &str = "I will check it.";
    let note = format!("{SENTINEL}: {COMMENTARY}");
    let (first, retry) = repair_responses(OPENING, &note);
    let marks = Captured::default();
    let _capturing = marks.install();
    let mut core = speaking(probing(&[T]));
    let (first, finished) = mapped_response(&first);
    let first: Vec<_> = first
        .into_iter()
        .flat_map(|turn| event(&mut core, turn))
        .collect();
    assert_eq!(output(&first), (OPENING.into(), vec![OPENING]));
    assert_eq!(output(&synthesised(&mut core, 0)).1, Vec::<&str>::new());
    let failed = event(&mut core, finished);
    assert_eq!(output(&failed), (String::new(), Vec::new()));
    assert_eq!(
        round(&failed).calls,
        [(
            CallId::new("history").unwrap(),
            ToolOutput::Error(ToolError::Invalid),
        )]
    );
    next_offering(&mut core, 1, &[T]);

    let (retry, finished) = mapped_response(&retry);
    let mut retry = retry.into_iter();
    for turn in retry.by_ref() {
        if matches!(turn, TurnEvent::ToolCallStarted { .. }) {
            assert_eq!(
                event(&mut core, turn),
                [
                    Effect::Data(DataToShell::Work {
                        run: R,
                        work: Work::Note(note.clone().into()),
                    }),
                    Effect::Data(DataToShell::Work {
                        run: R,
                        work: Work::CallStarted {
                            call: 1,
                            tool: Tool::Other,
                        },
                    }),
                ]
            );
            break;
        }
        assert_eq!(event(&mut core, turn), [], "commentary is held until retry");
    }
    let answered: Vec<_> = retry.flat_map(|turn| event(&mut core, turn)).collect();
    let final_text = "\n\nThe deadline is Friday.";
    assert_eq!(output(&answered), (final_text.into(), vec![final_text]));

    let effects = event(&mut core, finished);
    let [Effect::Store(StoreOp::CommitCall(call))] = effects.as_slice() else {
        panic!("one retry to commit");
    };
    let effects = core
        .handle(Input::CallCommitted {
            key: call.key.clone(),
            outcome: Committed::Done,
            then: None,
        })
        .expect("retry committed");
    assert_eq!(output(&effects), (String::new(), Vec::new()));
    let written = round(&effects);
    assert_eq!(
        written.calls,
        [(
            CallId::new("retry").unwrap(),
            ToolOutput::Text("probed small".into()),
        )]
    );
    let stored = written.text.as_ref().expect("stored note and reply");
    assert_eq!(&**stored, final_text);
    assert_eq!(
        stored
            .events()
            .iter()
            .map(|row| (row.kind, row.text))
            .collect::<Vec<_>>(),
        [
            (EventKind::Note, Some(note.as_str())),
            (EventKind::ToolCall, None),
            (EventKind::AssistantText, Some(final_text)),
        ]
    );
    assert_no_preview(&format!("{written:?}"), SENTINEL);
    assert_no_preview(&marks.text(), SENTINEL);
}

#[test]
fn after_an_error_a_final_answer_label_makes_earlier_text_a_note_and_answers_at_once() {
    let mut core = speaking(after_error(probing(&[T])));
    let mut streamed = Vec::new();
    for turn in mapped_response(LABELLED).0 {
        streamed.extend(event(&mut core, turn));
    }
    assert!(
        streamed.contains(&Effect::Data(DataToShell::Work {
            run: R,
            work: Work::Note("The label was too long.".into()),
        })),
        "the commentary before the answer is a note"
    );
    assert_eq!(
        output(&streamed),
        (
            "The deadline is Friday.".into(),
            vec!["The deadline is Friday."]
        ),
        "the answer is shown and spoken before the response ends"
    );
}

#[test]
fn labels_leave_a_response_that_follows_no_error_all_reply() {
    let mut core = speaking(probing(&[T]));
    let mut streamed = Vec::new();
    for turn in mapped_response(LABELLED).0 {
        streamed.extend(event(&mut core, turn));
    }
    assert_eq!(
        output(&streamed).0,
        "The label was too long.\n\nThe deadline is Friday."
    );
}

#[test]
fn after_an_error_commentary_that_ends_the_response_is_still_the_reply() {
    let mut core = speaking(after_error(probing(&[T])));
    assert_eq!(
        event(
            &mut core,
            TurnEvent::TextOpened(crate::engines::TextPhase::Commentary)
        ),
        Vec::new()
    );
    assert_eq!(phrase(&mut core, "I drew it smaller."), Vec::new());
    let ended = core.handle(completed(&core)).expect("final response");
    assert_eq!(output(&ended).0, "I drew it smaller.");
}
