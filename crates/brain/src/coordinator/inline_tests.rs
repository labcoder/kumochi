//! Inline compaction (B5): a run too large only because of its summary rewrites it under the run,
//! once per admission episode, fenced by deletes, Stop and replacements like any build.

use kumochi_protocol::message::{Deleted, EventId, ThreadId};

use super::{R, T, build_context, ends_failed, engine, fresh, kept, request};
use crate::context::{Built, Origin};
use crate::coordinator::{
    BuildContext, BuildKey, CompactBuilt, CompactContext, ContextBuilt, Coordinator, Effect, Input,
    JobAsk, LeaseId, SEND_DEADLINE, SendKey, Stale, StoreOp, SummaryText, Unbuilt,
};
use crate::engines::{Finish, RunRequest, TurnEvent};
use crate::store::{Failure, Generation};

const G: Generation = Generation(5);
const B: ThreadId = ThreadId(2);
const COVERS: (EventId, EventId) = (EventId(20), EventId(31));
const ROOM: usize = 500;

#[test]
fn lifecycle_inline_reader_is_owned_by_the_original_run() {
    let mut core = compacting();
    let read = core
        .current
        .live()
        .unwrap()
        .build
        .as_ref()
        .unwrap()
        .control
        .0
        .clone();
    assert_eq!(read.end, core.current.live().unwrap().control.0.end);
    assert_eq!(read.check(), Ok(()));
    core.handle(Input::Stop {
        run: R,
        revealed: vec![],
    })
    .unwrap();
    assert_eq!(read.check(), Err(crate::recall::Error::Ended));
}

fn key(attempt: u64) -> BuildKey {
    BuildKey {
        run: R,
        round: 1,
        attempt,
    }
}

fn too_large(attempt: u64, room: Option<usize>) -> Input {
    Input::ContextBuilt(ContextBuilt {
        key: key(attempt),
        snapshot: None,
        result: Err(Unbuilt::TooLarge { room }),
    })
}

fn compact_context(attempt: u64) -> Effect {
    Effect::Store(StoreOp::CompactContext(CompactContext {
        control: crate::recall::control::Control::new(
            std::time::Instant::now() + crate::coordinator::WALL_CLOCK,
        ),
        key: key(attempt),
        thread: T,
        snapshot: None,
        room: ROOM,
    }))
}

fn compact_built(attempt: u64, sources: &[ThreadId]) -> Input {
    Input::CompactBuilt(CompactBuilt {
        key: key(attempt),
        result: Ok(Some((
            JobAsk {
                generation: G,
                built: Built {
                    left_out: false,
                    request: request(),
                    sources: sources.to_vec(),
                },
                covers: Some(COVERS),
            },
            100,
        ))),
    })
}

fn start(attempt: u64) -> Effect {
    Effect::StartEngine {
        request: RunRequest {
            key: SendKey::Build(key(attempt)),
            run: R,
            thread: T,
            origin: Origin::Task(T),
            request: request(),
        },
    }
}

fn ready(attempt: u64) -> Input {
    Input::SendReady {
        key: SendKey::Build(key(attempt)),
        hold: None,
    }
}

fn granted(attempt: u64) -> Vec<Effect> {
    let lease = LeaseId {
        key: SendKey::Build(key(attempt)),
        send: 1,
    };
    vec![
        Effect::Grant(lease),
        Effect::ArmSendDeadline {
            lease,
            after: SEND_DEADLINE,
        },
    ]
}

fn stored(attempt: u64) -> Input {
    Input::SummaryStored {
        owner: SendKey::Build(key(attempt)),
        applied: true,
    }
}

fn store_summary(attempt: u64, text: &str) -> Effect {
    Effect::Store(StoreOp::StoreSummary {
        owner: SendKey::Build(key(attempt)),
        thread: T,
        generation: G,
        covers: COVERS,
        text: SummaryText(text.to_owned()),
        model: None,
    })
}

/// A later attempt of the run's first round, after its first build read the snapshot.
fn rebuilt(attempt: u64) -> Effect {
    Effect::Store(StoreOp::BuildContext(BuildContext {
        control: crate::recall::control::Control::new(
            std::time::Instant::now() + crate::coordinator::WALL_CLOCK,
        ),
        key: key(attempt),
        thread: T,
        origin: Origin::Task(T),
        snapshot: None,
        first: true,
        arrived: crate::coordinator::Arrived::of(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            crate::context::ConnectionTag(0),
        ),
        drawings: crate::drawing::Digest::default(),
        picture_models: Vec::new(),
        key_results: Vec::new(),
        refused_draws: 0,
        pictures: 0,
    }))
}

/// Run 10 in new task 4, whose first build was too large with its summary: inline compaction 2
/// read and was admitted, and its request started.
fn compacting() -> Coordinator {
    let mut core = fresh();
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    assert_eq!(
        core.handle(Input::TurnStored { run: R }),
        Ok(vec![kept(R), build_context(R, T, 1)])
    );
    assert_eq!(
        core.handle(too_large(1, Some(ROOM))),
        Ok(vec![compact_context(2)])
    );
    assert_eq!(core.handle(compact_built(2, &[T])), Ok(vec![start(2)]));
    core
}

#[test]
fn a_summary_too_large_for_the_turn_is_rewritten_under_the_run_then_built_again() {
    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::TextDelta(" Short".to_owned())
        )),
        Ok(Vec::new()),
        "the summary's text never reaches the shell"
    );
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![store_summary(2, "Short")])
    );
    assert_eq!(core.handle(stored(2)), Ok(vec![rebuilt(3)]));
    assert_eq!(core.handle(stored(2)), Err(Stale), "acknowledged once");
    assert_eq!(
        core.handle(too_large(3, Some(ROOM))),
        Ok(ends_failed(Failure::Budget)),
        "a second too-large build in the episode fails on its budget"
    );
}

/// The rewrite's own request holds none of the turn's words, so its grant isn't theirs: words sent
/// on to a cloud model by name stay local until the build after it is granted. Mutation: count any
/// grant of the run.
#[test]
fn a_summarys_grant_never_makes_a_turn_sent_on_the_clouds() {
    let mut core = compacting();
    let live = core.current.live_mut().expect("current");
    live.sent_on = Some(kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("luna").expect("slug"),
    });
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    let live = core.current.live().expect("current");
    assert!(live.sent_on.is_some(), "still to be granted");
}

#[test]
fn a_closed_text_item_in_a_summary_round_still_stores_the_summary() {
    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    for event in [
        TurnEvent::TextDelta(" Short".to_owned()),
        TurnEvent::TextClosed,
    ] {
        assert_eq!(
            core.handle(engine(super::engine_key(&core, R), event)),
            Ok(Vec::new())
        );
    }
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![store_summary(2, "Short")])
    );
}

#[test]
fn an_escaped_answer_is_cut_to_the_bytes_its_item_may_add() {
    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::TextDelta("\"".repeat(60))
        )),
        Ok(Vec::new())
    );
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![store_summary(2, &"\"".repeat(50))]),
        "60 quotes escape to 120 bytes; 50 take the whole allowance of 100"
    );
}

#[test]
fn formatting_the_run_never_shows_the_summary_being_collected() {
    const SENTINEL: &str = "sentinel: the rewritten summary of task four";
    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::TextDelta(SENTINEL.to_owned())
        )),
        Ok(Vec::new())
    );
    let shown = format!("{:?}", core.current.live());
    let byte_list = format!("{:?}", SENTINEL.as_bytes());
    assert!(!shown.contains("sentinel"), "the summary text leaked");
    assert!(
        !shown.contains(byte_list.trim_matches(['[', ']'])),
        "the summary bytes leaked"
    );
    assert!(
        shown.contains(&format!("text_bytes: {}", SENTINEL.len())),
        "the length is missing"
    );
}

#[test]
fn an_empty_summary_or_nothing_to_rewrite_fails_the_run_on_its_budget() {
    let mut core = compacting();
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(ends_failed(Failure::Budget))
    );
    let mut core = fresh();
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(too_large(1, Some(ROOM))).expect("current");
    assert_eq!(
        core.handle(Input::CompactBuilt(CompactBuilt {
            key: key(2),
            result: Ok(None),
        })),
        Ok(ends_failed(Failure::Budget))
    );
}

#[test]
fn a_delete_between_the_compact_read_and_the_grant_rebuilds_and_never_compacts_twice() {
    let mut core = fresh();
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    core.handle(Input::TurnStored { run: R }).expect("current");
    core.handle(too_large(1, Some(ROOM))).expect("current");
    assert_eq!(core.handle(compact_built(2, &[T, B])), Ok(vec![start(2)]));
    assert_eq!(
        core.handle(Input::Delete {
            thread: B,
            after_turns: 1,
            resend: false,
        }),
        Ok(vec![Effect::Store(StoreOp::Delete { thread: B })])
    );
    assert_eq!(
        core.handle(ready(2)),
        Ok(vec![
            Effect::CancelEngine { run: R },
            Effect::Rebuild(SendKey::Build(key(2))),
        ]),
        "the rebuild waits for the delete's answer"
    );
    let answered = core
        .handle(Input::Deleted {
            thread: B,
            outcome: Deleted::Hidden,
            last_run: None,
        })
        .expect("answered");
    assert!(answered.contains(&rebuilt(3)), "{answered:?}");
    assert_eq!(
        core.handle(too_large(3, Some(ROOM))),
        Ok(ends_failed(Failure::Budget)),
        "one inline compaction per admission episode, even across a delete's rebuild"
    );
}

#[test]
fn stop_or_a_replacement_leaves_a_held_summary_ack_stale() {
    for replace in [false, true] {
        let mut core = compacting();
        assert_eq!(core.handle(ready(2)), Ok(granted(2)));
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::TextDelta("Short".to_owned()),
        ))
        .expect("current");
        assert_eq!(
            core.handle(engine(
                super::engine_key(&core, R),
                TurnEvent::Finished(Finish::Completed)
            )),
            Ok(vec![store_summary(2, "Short")])
        );
        if replace {
            core.handle(Input::Turn {
                turn: 1,
                thread: Some(T),
                text: "again".into(),
            })
            .expect("a turn is never stale");
        } else {
            core.handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            })
            .expect("current");
        }
        assert_eq!(core.handle(stored(2)), Err(Stale));
        assert_eq!(core.handle(compact_built(2, &[T])), Err(Stale));
    }
}

#[test]
fn a_compaction_read_never_answers_a_normal_build_or_the_reverse() {
    let mut core = compacting();
    assert_eq!(core.handle(too_large(2, Some(ROOM))), Err(Stale));
    assert_eq!(core.handle(compact_built(1, &[T])), Err(Stale));
}

fn inline_read(
    core: &mut Coordinator,
    choice: kumochi_protocol::message::ModelChoice,
) -> CompactBuilt {
    use crate::context::{ConnectionTag, RunSnapshot};
    use kumochi_protocol::message::AssistantName;
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "words".into(),
    })
    .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let effects = core
        .handle(Input::ContextBuilt(ContextBuilt {
            key: key(1),
            snapshot: Some(RunSnapshot {
                origin: Origin::Task(T),
                assistant: AssistantName::new("Kumo").unwrap(),
                user: None,
                choice: Some(choice),
                connection: ConnectionTag(0),
                help_instructions: None,
            }),
            result: Err(Unbuilt::TooLarge { room: Some(ROOM) }),
        }))
        .unwrap();
    let [Effect::Store(StoreOp::CompactContext(read))] = &effects[..] else {
        panic!("inline compaction starts reading");
    };
    let inline_choice = read.snapshot.as_ref().unwrap().choice.clone();
    let Input::CompactBuilt(mut done) = compact_built(2, &[T]) else {
        unreachable!();
    };
    let Ok(Some((ask, _))) = &mut done.result else {
        unreachable!();
    };
    ask.built.request.choice = inline_choice;
    done
}

#[test]
fn chatgpt_inline_and_its_rebuild_use_the_same_granted_effort() {
    use crate::context::ConnectionTag;
    use crate::coordinator::{Availability, Ready};
    use kumochi_protocol::message::{
        ConnectionKind, Effort, EffortSet, ModelChoice, ModelInfo, ModelName, ModelSlug,
    };

    let slug = ModelSlug::new("sparse").unwrap();
    let catalog = |effort| {
        Input::Engines(
            ConnectionKind::ChatGpt,
            Availability::Ready(Ready {
                connection: ConnectionTag(0),
                models: vec![ModelInfo {
                    slug: slug.clone(),
                    display_name: ModelName::new("Sparse").unwrap(),
                    supported_efforts: EffortSet::new([effort]),
                }],
                trusted_draw: false,
                images: Some(Vec::new()),
            }),
        )
    };
    let mut core = fresh();
    core.handle(catalog(Effort::High)).unwrap();
    let done = inline_read(
        &mut core,
        ModelChoice {
            model: slug.clone(),
            effort: Effort::XHigh,
            connection: ConnectionKind::ChatGpt,
        },
    );
    let assert_body = |effects: &[Effect], attempt| {
        let [Effect::StartEngine { request }] = effects else {
            panic!("eligible request starts");
        };
        assert_eq!(request.key, SendKey::Build(key(attempt)));
        let body = crate::engines::responses::body(&request.request).unwrap();
        assert_eq!(body["model"], "sparse");
        assert_eq!(body["reasoning"]["effort"], "high");
    };
    assert_body(&core.handle(Input::CompactBuilt(done)).unwrap(), 2);
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    core.handle(catalog(Effort::Medium)).unwrap();
    core.handle(Input::SendSettled {
        lease: LeaseId {
            key: SendKey::Build(key(2)),
            send: 1,
        },
    })
    .unwrap();
    core.handle(engine(key(2), TurnEvent::TextDelta(" Short".to_owned())))
        .unwrap();
    core.handle(engine(key(2), TurnEvent::Finished(Finish::Completed)))
        .unwrap();
    let effects = core.handle(stored(2)).unwrap();
    let [Effect::Store(StoreOp::BuildContext(read))] = &effects[..] else {
        panic!("the summary write starts the rebuild");
    };
    let rebuilt_choice = read.snapshot.as_ref().unwrap().choice.clone().unwrap();
    assert_eq!(rebuilt_choice.effort, Effort::High);
    let effects = core
        .handle(Input::ContextBuilt(ContextBuilt {
            key: read.key,
            snapshot: None,
            result: Ok(Built {
                left_out: false,
                request: crate::context::ModelRequest {
                    choice: Some(rebuilt_choice),
                    ..request()
                },
                sources: vec![T],
            }),
        }))
        .unwrap();
    assert_body(&effects, 3);
    let lease = LeaseId {
        key: SendKey::Build(key(3)),
        send: 2,
    };
    assert_eq!(
        core.handle(ready(3)),
        Ok(vec![
            Effect::Grant(lease),
            Effect::ArmSendDeadline {
                lease,
                after: SEND_DEADLINE
            },
        ])
    );
}

/// A run on `kind` too large with its summary, whose compaction round is granted on its own route.
fn compacting_on(kind: kumochi_protocol::message::ConnectionKind) -> Coordinator {
    use kumochi_protocol::message::{
        AssistantName, Effort, ModelChoice, ModelInfo, ModelName, ModelSlug, RunId,
    };

    use crate::context::{ConnectionTag, RunSnapshot};
    use crate::coordinator::{Availability, Ready};

    let snapshot = RunSnapshot {
        origin: Origin::Task(T),
        assistant: AssistantName::new("Kumo").expect("name"),
        user: None,
        choice: Some(ModelChoice {
            connection: kind,
            model: ModelSlug::new("haiku").expect("slug"),
            effort: Effort::Low,
        }),
        connection: ConnectionTag(7),
        help_instructions: None,
    };
    let mut core = Coordinator::new(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
    core.handle(Input::Engines(
        kind,
        Availability::Ready(Ready {
            connection: ConnectionTag(3),
            models: vec![ModelInfo {
                slug: ModelSlug::new("haiku").expect("slug"),
                display_name: ModelName::new("Haiku").expect("name"),
                supported_efforts: kumochi_protocol::message::EffortSet::new([Effort::Low]),
            }],
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    ))
    .expect("never stale");
    core.handle(Input::Turn {
        turn: 1,
        thread: None,
        text: "hi".into(),
    })
    .expect("a turn is never stale");
    assert_eq!(
        core.handle(Input::TurnStored { run: R }),
        Ok(vec![kept(R), {
            let mut expected = build_context(R, T, 1);
            if let Effect::Store(StoreOp::BuildContext(build)) = &mut expected {
                build.arrived = crate::coordinator::Arrived::of(kind, ConnectionTag(3));
            }
            expected
        }])
    );
    let Effect::Store(StoreOp::CompactContext(mut read)) = compact_context(2) else {
        unreachable!("compact_context reads");
    };
    read.snapshot = Some(snapshot.clone());
    assert_eq!(
        core.handle(Input::ContextBuilt(ContextBuilt {
            key: key(1),
            snapshot: Some(snapshot),
            result: Err(Unbuilt::TooLarge { room: Some(ROOM) }),
        })),
        Ok(vec![Effect::Store(StoreOp::CompactContext(read))])
    );
    assert_eq!(core.handle(compact_built(2, &[T])), Ok(vec![start(2)]));
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    core
}

/// Test 6: a run on Claude Code too large with its summary compacts inline on its own route, once,
/// and the round's usage fails nothing.
#[test]
fn a_claude_code_run_compacts_inline_and_its_usage_fails_nothing() {
    use crate::engines::{Tokens, Usage};

    let mut core = compacting_on(kumochi_protocol::message::ConnectionKind::ClaudeCode);
    for event in [
        TurnEvent::TextDelta(" Short".to_owned()),
        TurnEvent::Usage(Usage {
            whole: Tokens::default(),
            first_request: None,
        }),
    ] {
        assert_eq!(
            core.handle(engine(super::engine_key(&core, R), event)),
            Ok(Vec::new())
        );
    }
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![store_summary(2, "Short")])
    );
}

/// How a turn is saved when its compaction fails with no cause of its own.
const REFUSED_UNSENT: Failure = Failure::Connection(kumochi_protocol::message::HistoryFailure {
    cause: kumochi_protocol::message::HistoryFailureCause::Refused,
    delivery: kumochi_protocol::message::DeliveryProof::NotSent,
});

#[test]
fn a_refused_rewrite_does_not_blame_the_message_but_keeps_account_causes() {
    use crate::engines::EngineFailure;
    use kumochi_protocol::message::{
        ConnectionKind, DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause,
    };

    for (key, shown, cause) in [
        (
            ErrorKey::ClaudeCodeInvalid,
            ErrorKey::RequestRefused,
            HistoryFailureCause::Refused,
        ),
        (
            ErrorKey::ClaudeCodeBilling,
            ErrorKey::ClaudeCodeBilling,
            HistoryFailureCause::ClaudeCodeBilling,
        ),
    ] {
        let mut core = compacting_on(ConnectionKind::ClaudeCode);
        let finish = Finish::Failed(EngineFailure::ClaudeProvider(key));
        let failure = Failure::Connection(HistoryFailure {
            cause,
            delivery: DeliveryProof::NotSent,
        });
        assert_eq!(
            core.handle(engine(
                super::engine_key(&core, R),
                TurnEvent::Finished(finish)
            )),
            Ok(failed_with(failure, shown.into()))
        );
    }
}

/// A compaction question Claude Code refuses fails the run, and writes no summary.
#[test]
fn a_refused_claude_code_compaction_fails_the_run() {
    use kumochi_protocol::message::ErrorKey;

    use crate::engines::EngineFailure;

    let mut core = compacting_on(kumochi_protocol::message::ConnectionKind::ClaudeCode);
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(EngineFailure::Claude(
                ErrorKey::ClaudeCodeBudget.into()
            ))),
        )),
        Ok(failed_with(
            REFUSED_UNSENT,
            ErrorKey::ClaudeCodeBudget.into()
        ))
    );
}

/// A compaction the provider refuses fails the run with the provider's own reason, as a round's
/// failure does: a 401 shows the rejected-key notice, not a bare failure.
#[test]
fn a_refused_anthropic_compaction_fails_the_run_with_its_reason() {
    use kumochi_protocol::Secret;
    use kumochi_protocol::message::{Action, ErrorKey, UserError};
    use zeroize::Zeroizing;

    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use crate::engines::EngineFailure;

    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    let refused =
        ProviderFailure::answered(401, Secret::new(Zeroizing::new(Vec::new()))).expect("a 401");
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(EngineFailure::Anthropic(
                Anthropic::Provider(refused)
            ))),
        )),
        Ok(failed_with(
            REFUSED_UNSENT,
            UserError::new(
                ErrorKey::AnthropicKeyRejected,
                Vec::new(),
                vec![Action::OpenSettings]
            )
            .expect("one action")
        ))
    );
}

/// A compaction refused for a spent budget keeps the budget as history's cause, and its summary
/// text is never taken as delivery of the user's turn.
#[test]
fn a_spent_compaction_keeps_the_budget_cause_and_no_user_delivery() {
    use kumochi_protocol::message::{DeliveryProof, HistoryFailure, HistoryFailureCause};

    use crate::connections::model::error::Failure as Responses;
    use crate::engines::EngineFailure;

    let mut core = compacting();
    assert_eq!(core.handle(ready(2)), Ok(granted(2)));
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::TextDelta("a summary so far".into()),
        )),
        Ok(Vec::new())
    );
    let effects = core
        .handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(Responses::Spent))),
        ))
        .expect("the current run");
    let ended = effects
        .iter()
        .find(|effect| {
            matches!(
                effect,
                Effect::Store(crate::coordinator::StoreOp::EndRun { .. })
            )
        })
        .expect("the run ends");
    assert_eq!(
        ended,
        &super::end_run(
            None,
            None,
            super::RunEnd::Failed(Failure::Connection(HistoryFailure {
                cause: HistoryFailureCause::LiveBudgetSpent,
                delivery: DeliveryProof::NotSent,
            }))
        )
    );
}

/// A message whose summary rewrite fails was never sent itself, and is saved so, with the rewrite's
/// cause when it has one. Mutation: save it as the generic failure.
#[test]
fn a_failed_compaction_saves_its_message_as_not_sent() {
    use kumochi_protocol::message::{DeliveryProof, HistoryFailure, HistoryFailureCause};

    use crate::connections::model::error::Failure as Responses;
    use crate::engines::EngineFailure;

    for (failure, cause) in [
        (
            Responses::Unreachable,
            HistoryFailureCause::ChatGptUnreachable,
        ),
        (Responses::Transport, HistoryFailureCause::Refused),
    ] {
        let mut core = compacting();
        assert_eq!(core.handle(ready(2)), Ok(granted(2)));
        let effects = core
            .handle(engine(
                super::engine_key(&core, R),
                TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(failure))),
            ))
            .expect("the current run");
        let end = super::RunEnd::Failed(Failure::Connection(HistoryFailure {
            cause,
            delivery: DeliveryProof::NotSent,
        }));
        assert!(
            effects.contains(&super::end_run(None, None, end)),
            "{failure:?}: {effects:?}"
        );
    }
}

/// A rewrite that fails in a later round proves nothing of the message, which the first round's
/// request carried. Mutation: count any failed rewrite as proof that the message wasn't sent.
#[test]
fn a_failed_compaction_after_the_messages_own_grant_stays_generic() {
    use super::tools::{called, completed, probing};
    use crate::connections::model::error::Failure as Responses;
    use crate::engines::EngineFailure;

    let mut core = probing(&[T]);
    core.handle(ready(1)).expect("the message's own grant");
    for event in called(1) {
        core.handle(engine(super::engine_key(&core, R), event))
            .expect("the first round");
    }
    core.handle(completed(&core)).expect("the first round");
    core.handle(Input::RoundStored { run: R, round: 1 })
        .expect("the second round");
    let build = super::engine_key(&core, R);
    core.handle(Input::ContextBuilt(ContextBuilt {
        key: build,
        snapshot: None,
        result: Err(Unbuilt::TooLarge { room: Some(ROOM) }),
    }))
    .expect("too large with its summary");
    let rewrite = super::engine_key(&core, R);
    assert_eq!((rewrite.round, rewrite.attempt > build.attempt), (2, true));
    let Input::CompactBuilt(mut read) = compact_built(rewrite.attempt, &[T]) else {
        unreachable!("the compaction's read");
    };
    read.key = rewrite;
    core.handle(Input::CompactBuilt(read)).expect("admitted");
    let effects = core
        .handle(engine(
            rewrite,
            TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(Responses::Transport))),
        ))
        .expect("the current run");
    let end = super::RunEnd::Failed(Failure::Engine);
    assert!(
        effects.contains(&super::end_run(None, None, end)),
        "{effects:?}"
    );
}

/// OSC-840: a key the account found refused ends the run compacting on it with the rejected-key
/// notice, whether the account's word or the round's own 401 comes first; the route change after
/// it is quiet.
#[test]
fn a_refused_keys_inline_compaction_fails_with_the_rejected_key_notice_in_either_order() {
    use kumochi_protocol::Secret;
    use kumochi_protocol::message::{Action, ConnectionKind, ErrorKey, UserError};
    use zeroize::Zeroizing;

    use crate::connections::anthropic::error::{Failure as Anthropic, ProviderFailure};
    use crate::context::ConnectionTag;
    use crate::coordinator::availability::model_unavailable;
    use crate::coordinator::{Availability, RefusedKey};
    use crate::engines::EngineFailure;

    // The compaction's grant couldn't carry the turn, so either way it's saved as not sent.
    let rejected = |end| -> Result<Vec<Effect>, Stale> {
        Ok(failed_with(
            end,
            UserError::new(
                ErrorKey::AnthropicKeyRejected,
                Vec::new(),
                vec![Action::OpenSettings],
            )
            .expect("one action"),
        ))
    };
    let gone = || {
        Input::Engines(
            ConnectionKind::AnthropicKey,
            Availability::Unavailable(model_unavailable()),
        )
    };
    for engine_first in [false, true] {
        let mut core = compacting_on(ConnectionKind::AnthropicKey);
        let refused =
            ProviderFailure::answered(401, Secret::new(Zeroizing::new(Vec::new()))).expect("a 401");
        let round = engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Failed(EngineFailure::Anthropic(
                Anthropic::Provider(refused),
            ))),
        );
        let told = Input::KeyRefused(RefusedKey(ConnectionTag(3), None));
        let steps = if engine_first {
            [
                (round, rejected(REFUSED_UNSENT)),
                (told, Ok(Vec::new())),
                (gone(), Ok(Vec::new())),
            ]
        } else {
            [
                (told, rejected(REFUSED_UNSENT)),
                (gone(), Ok(Vec::new())),
                (round, Err(Stale)),
            ]
        };
        for (input, expected) in steps {
            assert_eq!(core.handle(input), expected, "engine first: {engine_first}");
        }
    }
}

/// The run's failure as `ends_failed` has it, with `reason` as its notice.
fn failed_with(end: Failure, reason: kumochi_protocol::message::UserError) -> Vec<Effect> {
    let mut failed = ends_failed(end);
    let Effect::Control(kumochi_protocol::message::ControlToShell::RunState { error, .. }) =
        &mut failed[1]
    else {
        panic!("the run's failed state");
    };
    *error = Some(reason);
    failed
}
